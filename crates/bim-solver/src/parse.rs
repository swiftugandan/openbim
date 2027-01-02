//! Text parser for symbolic [`Expr`] equations and a general fixed/free
//! Levenberg–Marquardt solver ([`solve_exprs`]) backed by exact symbolic
//! differentiation ([`Expr::diff`]).

use std::collections::BTreeMap;
use std::fmt;

use crate::{levenberg_marquardt, linalg, Expr, Status, INCONSISTENT_RESIDUAL, RANK_TOLERANCE};

/// Error returned by [`parse_expr`] or [`parse_equation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// Human-readable description of the syntax or semantic error.
    pub message: String,
    /// Byte offset in the input string where the error occurred.
    pub pos: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at byte {}: {}", self.pos, self.message)
    }
}

impl std::error::Error for ParseError {}

/// A parsed symbolic expression or residual equation (`lhs - rhs = 0`).
#[derive(Debug, Clone)]
pub struct ParsedEquation {
    /// Residual expression whose root satisfies the equation (`lhs - rhs` for
    /// `lhs = rhs`, or the bare expression itself when no `=` is present).
    pub expr: Expr,
    /// Distinct variable names referenced by `expr`, ordered by variable index
    /// (`vars[i]` corresponds to `Expr::var(i)`).
    pub vars: Vec<String>,
    /// When the input has the form `single_var = rhs` and `single_var` does not
    /// appear in `rhs`, holds that variable name to indicate directed dependency.
    pub lhs_target: Option<String>,
}

/// Outcome of [`solve_exprs`].
#[derive(Debug, Clone, PartialEq)]
pub struct ExprReport {
    /// Classification of the system over the free variables at the solution.
    pub status: Status,
    /// Euclidean norm of the residual vector after solving.
    pub residual: f64,
    /// Remaining degrees of freedom: `free_vars − rank(J)`.
    pub dof: usize,
    /// Numerical Jacobian rank over the free variables.
    pub rank: usize,
}

/// Parses a single symbolic arithmetic expression (no `=`).
pub fn parse_expr(input: &str) -> Result<ParsedEquation, ParseError> {
    let mut p = Parser::new(input);
    let expr = p.parse_add()?;
    p.skip_ws();
    if !p.eof() {
        return Err(p.err(format!("unexpected trailing input `{}`", &input[p.pos..])));
    }
    Ok(ParsedEquation { expr, vars: p.vars, lhs_target: None })
}

/// Parses a symbolic equation `lhs = rhs` (producing residual `lhs - rhs`) or a
/// bare expression `expr` (producing residual `expr = 0`).
///
/// Supported syntax:
/// - finite numeric literals (including scientific notation)
/// - variables `name` or `entity.prop` (`[A-Za-z_][A-Za-z0-9_]*`)
/// - operators `+`, `-`, `*`, `/`, `^` (non-negative integer constant exponent `0..=16`)
/// - unary `+`, `-` and parentheses `(...)`
/// - functions `sqrt(e)`, `hypot(dx, dy)`, `pow(e, n)`, `distance(a, b)`,
///   `distance(x1, y1, x2, y2)`, and `distance3(a, b)`
pub fn parse_equation(input: &str) -> Result<ParsedEquation, ParseError> {
    if input.trim().is_empty() {
        return Err(ParseError { message: "empty expression".into(), pos: 0 });
    }
    let eq_positions: Vec<usize> = input.bytes().enumerate().filter_map(|(i, b)| (b == b'=').then_some(i)).collect();
    if eq_positions.len() > 1 {
        return Err(ParseError { message: "multiple `=` operators in equation".into(), pos: eq_positions[1] });
    }
    if let Some(&eq_pos) = eq_positions.first() {
        let lhs_str = &input[..eq_pos];
        let rhs_str = &input[eq_pos + 1..];
        if lhs_str.trim().is_empty() {
            return Err(ParseError { message: "missing left-hand side of `=`".into(), pos: eq_pos });
        }
        if rhs_str.trim().is_empty() {
            return Err(ParseError { message: "missing right-hand side of `=`".into(), pos: eq_pos + 1 });
        }
        let mut p = Parser::new(lhs_str);
        let lhs_trimmed = lhs_str.trim();
        let lhs_is_single_var = is_var_token(lhs_trimmed);
        let lhs = p.parse_add()?;
        p.skip_ws();
        if !p.eof() {
            return Err(p.err(format!("unexpected token in left-hand side `{}`", &lhs_str[p.pos..])));
        }
        let lhs_vars_snapshot = p.vars.clone();
        let mut rp = Parser::with_vars(rhs_str, eq_pos + 1, p.vars, p.var_map);
        let rhs = rp.parse_add()?;
        rp.skip_ws();
        if !rp.eof() {
            return Err(rp.err(format!("unexpected trailing input `{}`", &rhs_str[rp.pos..])));
        }
        let rhs_uses_lhs = if lhs_is_single_var && lhs_vars_snapshot.len() == 1 {
            rhs.vars().contains(&0)
        } else {
            false
        };
        let lhs_target = if lhs_is_single_var && lhs_vars_snapshot.len() == 1 && !rhs_uses_lhs {
            Some(lhs_vars_snapshot[0].clone())
        } else {
            None
        };
        Ok(ParsedEquation { expr: lhs - rhs, vars: rp.vars, lhs_target })
    } else {
        parse_expr(input)
    }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_var_token(s: &str) -> bool {
    let mut parts = s.split('.');
    let Some(first) = parts.next() else { return false };
    let valid_part = |part: &str| {
        let bytes = part.as_bytes();
        !bytes.is_empty() && is_ident_start(bytes[0]) && bytes[1..].iter().all(|&b| is_ident_cont(b))
    };
    if !valid_part(first) {
        return false;
    }
    match (parts.next(), parts.next()) {
        (None, None) => true,
        (Some(second), None) => valid_part(second),
        _ => false,
    }
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    base_offset: usize,
    vars: Vec<String>,
    var_map: BTreeMap<String, usize>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self::with_vars(src, 0, Vec::new(), BTreeMap::new())
    }

    fn with_vars(src: &'a str, base_offset: usize, vars: Vec<String>, var_map: BTreeMap<String, usize>) -> Self {
        Self { src, bytes: src.as_bytes(), pos: 0, base_offset, vars, var_map }
    }

    fn err(&self, message: impl Into<String>) -> ParseError {
        ParseError { message: message.into(), pos: self.base_offset + self.pos }
    }

    fn eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn intern_var(&mut self, name: &str) -> Expr {
        let idx = if let Some(&existing) = self.var_map.get(name) {
            existing
        } else {
            let next = self.vars.len();
            self.vars.push(name.to_string());
            self.var_map.insert(name.to_string(), next);
            next
        };
        Expr::var(idx)
    }

    fn parse_add(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_mul()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    lhs = lhs + self.parse_mul()?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    lhs = lhs - self.parse_mul()?;
                }
                _ => return Ok(lhs),
            }
        }
    }

    fn parse_mul(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_unary()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    lhs = lhs * self.parse_unary()?;
                }
                Some(b'/') => {
                    self.pos += 1;
                    lhs = lhs / self.parse_unary()?;
                }
                _ => return Ok(lhs),
            }
        }
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        self.skip_ws();
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(b'-') => {
                self.pos += 1;
                Ok(-self.parse_unary()?)
            }
            _ => self.parse_pow(),
        }
    }

    fn parse_pow(&mut self) -> Result<Expr, ParseError> {
        let base = self.parse_primary()?;
        self.skip_ws();
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp_pos = self.base_offset + self.pos;
            let exp_expr = self.parse_unary()?;
            let exp = int_exponent(&exp_expr, exp_pos)?;
            Ok(pow_int(base, exp))
        } else {
            Ok(base)
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        self.skip_ws();
        let Some(b) = self.peek() else {
            return Err(self.err("unexpected end of expression"));
        };
        if b == b'(' {
            self.pos += 1;
            let inner = self.parse_add()?;
            self.skip_ws();
            if self.peek() != Some(b')') {
                return Err(self.err("expected `)`"));
            }
            self.pos += 1;
            return Ok(inner);
        }
        if b.is_ascii_digit() || b == b'.' {
            return self.parse_number();
        }
        if is_ident_start(b) {
            return self.parse_ident_or_call();
        }
        Err(self.err(format!("unexpected character `{}`", b as char)))
    }

    fn parse_number(&mut self) -> Result<Expr, ParseError> {
        let start = self.pos;
        let mut saw_digit = false;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                saw_digit = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    saw_digit = true;
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        if !saw_digit {
            return Err(self.err("invalid numeric literal"));
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while let Some(b) = self.peek() {
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.pos == exp_start {
                return Err(self.err("invalid exponent in numeric literal"));
            }
        }
        let tok = &self.src[start..self.pos];
        let val: f64 = tok.parse().map_err(|_| ParseError {
            message: format!("invalid number `{tok}`"),
            pos: self.base_offset + start,
        })?;
        if !val.is_finite() {
            return Err(ParseError {
                message: format!("non-finite number `{tok}`"),
                pos: self.base_offset + start,
            });
        }
        Ok(Expr::constant(val))
    }

    fn parse_ident(&mut self) -> String {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if is_ident_cont(b) {
                self.pos += 1;
            } else {
                break;
            }
        }
        self.src[start..self.pos].to_string()
    }

    fn parse_dotted_name(&mut self) -> Result<String, ParseError> {
        self.skip_ws();
        let first = self.parse_ident();
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !self.peek().is_some_and(is_ident_start) {
                return Err(self.err("expected property name after `.`"));
            }
            let prop = self.parse_ident();
            Ok(format!("{first}.{prop}"))
        } else {
            Ok(first)
        }
    }

    fn parse_raw_entity_arg(&mut self) -> Result<String, ParseError> {
        self.skip_ws();
        let start = self.pos;
        if !self.peek().is_some_and(is_ident_start) {
            return Err(self.err("expected entity reference identifier"));
        }
        let ident = self.parse_ident();
        self.skip_ws();
        if !matches!(self.peek(), Some(b',' | b')')) {
            self.pos = start;
            return Err(self.err("expected bare entity reference"));
        }
        Ok(ident)
    }

    fn parse_ident_or_call(&mut self) -> Result<Expr, ParseError> {
        let start = self.pos;
        let name = self.parse_ident();
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !self.peek().is_some_and(is_ident_start) {
                return Err(self.err("expected property name after `.`"));
            }
            let prop = self.parse_ident();
            return Ok(self.intern_var(&format!("{name}.{prop}")));
        }
        self.skip_ws();
        if self.peek() == Some(b'(') {
            self.pos += 1;
            return self.parse_call(&name, start);
        }
        Ok(self.intern_var(&name))
    }

    fn expect_comma(&mut self) -> Result<(), ParseError> {
        self.skip_ws();
        if self.peek() != Some(b',') {
            return Err(self.err("expected `,`"));
        }
        self.pos += 1;
        Ok(())
    }

    fn expect_rparen(&mut self) -> Result<(), ParseError> {
        self.skip_ws();
        if self.peek() != Some(b')') {
            return Err(self.err("expected `)`"));
        }
        self.pos += 1;
        Ok(())
    }

    fn parse_call(&mut self, name: &str, name_start: usize) -> Result<Expr, ParseError> {
        match name {
            "sqrt" => {
                let a = self.parse_add()?;
                self.expect_rparen()?;
                Ok(a.sqrt())
            }
            "hypot" => {
                let dx = self.parse_add()?;
                self.expect_comma()?;
                let dy = self.parse_add()?;
                self.expect_rparen()?;
                Ok((dx.clone() * dx + dy.clone() * dy).sqrt())
            }
            "pow" => {
                let base = self.parse_add()?;
                self.expect_comma()?;
                let exp_pos = self.base_offset + self.pos;
                let exp_expr = self.parse_add()?;
                self.expect_rparen()?;
                let exp = int_exponent(&exp_expr, exp_pos)?;
                Ok(pow_int(base, exp))
            }
            "distance" => {
                // Support both `distance(a, b)` (2D entity anchors) and `distance(x1, y1, x2, y2)`.
                let saved_pos = self.pos;
                let saved_vars_len = self.vars.len();
                if let Ok(a) = self.parse_raw_entity_arg() {
                    if self.peek() == Some(b',') {
                        self.pos += 1;
                        if let Ok(b) = self.parse_raw_entity_arg() {
                            if self.peek() == Some(b')') {
                                self.pos += 1;
                                let ax = self.intern_var(&format!("{a}.x"));
                                let ay = self.intern_var(&format!("{a}.y"));
                                let bx = self.intern_var(&format!("{b}.x"));
                                let by = self.intern_var(&format!("{b}.y"));
                                let dx = bx - ax;
                                let dy = by - ay;
                                return Ok((dx.clone() * dx + dy.clone() * dy).sqrt());
                            }
                        }
                    }
                }
                self.pos = saved_pos;
                debug_assert_eq!(self.vars.len(), saved_vars_len);
                let x1 = self.parse_add()?;
                self.expect_comma()?;
                let y1 = self.parse_add()?;
                self.expect_comma()?;
                let x2 = self.parse_add()?;
                self.expect_comma()?;
                let y2 = self.parse_add()?;
                self.expect_rparen()?;
                let dx = x2 - x1;
                let dy = y2 - y1;
                Ok((dx.clone() * dx + dy.clone() * dy).sqrt())
            }
            "distance3" => {
                let a = self.parse_dotted_name()?;
                self.expect_comma()?;
                let b = self.parse_dotted_name()?;
                self.expect_rparen()?;
                let ax = self.intern_var(&format!("{a}.x"));
                let ay = self.intern_var(&format!("{a}.y"));
                let az = self.intern_var(&format!("{a}.z"));
                let bx = self.intern_var(&format!("{b}.x"));
                let by = self.intern_var(&format!("{b}.y"));
                let bz = self.intern_var(&format!("{b}.z"));
                let dx = bx - ax;
                let dy = by - ay;
                let dz = bz - az;
                Ok((dx.clone() * dx + dy.clone() * dy + dz.clone() * dz).sqrt())
            }
            _ => Err(ParseError {
                message: format!("unknown function `{name}`"),
                pos: self.base_offset + name_start,
            }),
        }
    }
}

fn int_exponent(e: &Expr, pos: usize) -> Result<u32, ParseError> {
    let Some(c) = e.as_constant() else {
        return Err(ParseError { message: "exponent must be a constant non-negative integer".into(), pos });
    };
    if !c.is_finite() || c < 0.0 || c.fract() != 0.0 || c > 16.0 {
        return Err(ParseError { message: format!("exponent {c} must be an integer in 0..=16"), pos });
    }
    Ok(c as u32)
}

fn pow_int(base: Expr, exp: u32) -> Expr {
    if exp == 0 {
        return Expr::constant(1.0);
    }
    let mut acc = base.clone();
    for _ in 1..exp {
        acc = acc * base.clone();
    }
    acc
}

/// Solves a system of symbolic scalar residual equations `eqs[r](vars) = 0` over
/// the subset of variables where `fixed[i]` is `false`, using exact symbolic
/// differentiation and Levenberg–Marquardt.
///
/// Variables with `fixed[i] == true` are held constant. Non-finite Jacobian
/// entries (such as at a zero-length `sqrt`) are treated as zero; if the solver
/// would produce non-finite coordinates, `vars` is left untouched and
/// [`Status::Inconsistent`] is returned.
///
/// # Panics
/// If `vars.len() != fixed.len()`.
pub fn solve_exprs(vars: &mut [f64], fixed: &[bool], eqs: &[Expr]) -> ExprReport {
    assert_eq!(vars.len(), fixed.len(), "vars and fixed lengths must match");
    let free_indices: Vec<usize> = fixed
        .iter()
        .enumerate()
        .filter_map(|(i, &is_fixed)| (!is_fixed).then_some(i))
        .collect();
    let n_free = free_indices.len();
    let m = eqs.len();

    let mut jac_entries: Vec<(usize, usize, Expr)> = Vec::new();
    for (r, eq) in eqs.iter().enumerate() {
        for (col, &vi) in free_indices.iter().enumerate() {
            let d = eq.diff(vi);
            if d.as_constant() != Some(0.0) {
                jac_entries.push((r, col, d));
            }
        }
    }

    let eval = |free_x: &[f64], full: &mut [f64], f: &mut [f64], j: Option<&mut [f64]>| {
        for (col, &vi) in free_indices.iter().enumerate() {
            full[vi] = free_x[col];
        }
        for (fr, eq) in f.iter_mut().zip(eqs) {
            *fr = eq.eval(full);
        }
        if let Some(j) = j {
            j.iter_mut().for_each(|v| *v = 0.0);
            for (r, col, d) in &jac_entries {
                let v = d.eval(full);
                j[r * n_free + col] = if v.is_finite() { v } else { 0.0 };
            }
        }
    };

    let mut free_x: Vec<f64> = free_indices.iter().map(|&i| vars[i]).collect();
    let mut full = vars.to_vec();
    if m > 0 && n_free > 0 {
        levenberg_marquardt(|fx, f, j| eval(fx, &mut full, f, j), &mut free_x, m);
        if free_x.iter().all(|v| v.is_finite()) {
            for (col, &vi) in free_indices.iter().enumerate() {
                vars[vi] = free_x[col];
            }
        } else {
            free_x = free_indices.iter().map(|&i| vars[i]).collect();
        }
    }

    let mut f = vec![0.0; m];
    let mut j = vec![0.0; m * n_free];
    let mut eval_full = vars.to_vec();
    eval(&free_x, &mut eval_full, &mut f, Some(&mut j));
    let residual = f.iter().map(|v| v * v).sum::<f64>().sqrt();
    let rank = linalg::rank(&j, m, n_free, RANK_TOLERANCE);
    let dof = n_free - rank;
    let status = if !(residual <= INCONSISTENT_RESIDUAL) {
        Status::Inconsistent
    } else if dof > 0 {
        Status::UnderConstrained
    } else if m > rank {
        Status::OverConstrained
    } else {
        Status::WellConstrained
    };
    ExprReport { status, residual, dof, rank }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linear_datum_equation_and_solves() {
        let eq = parse_equation("b.elevation = a.elevation + 3.2").unwrap();
        assert_eq!(eq.vars, vec!["b.elevation", "a.elevation"]);
        assert_eq!(eq.lhs_target.as_deref(), Some("b.elevation"));
        let mut vars = [0.0, 1.5];
        let fixed = [false, true];
        let rep = solve_exprs(&mut vars, &fixed, &[eq.expr]);
        assert_eq!(rep.status, Status::WellConstrained);
        assert!(rep.residual < 1e-12);
        assert!((vars[0] - 4.7).abs() < 1e-12);
        assert_eq!(vars[1], 1.5);
    }

    #[test]
    fn parses_distance_function_and_converges() {
        let eq = parse_equation("distance(a, b) = 4.0").unwrap();
        assert_eq!(eq.vars, vec!["a.x", "a.y", "b.x", "b.y"]);
        assert_eq!(eq.lhs_target, None);
        let mut vars = [0.0, 0.0, 3.0, 0.0];
        let fixed = [true, true, false, false];
        let rep = solve_exprs(&mut vars, &fixed, &[eq.expr]);
        assert_eq!(rep.status, Status::UnderConstrained);
        assert_eq!(rep.dof, 1);
        assert!(rep.residual < 1e-12);
        let d = (vars[2] - vars[0]).hypot(vars[3] - vars[1]);
        assert!((d - 4.0).abs() < 1e-12);
    }

    #[test]
    fn detects_inconsistent_and_overconstrained_equations() {
        let e1 = parse_equation("x = 3.0").unwrap();
        let e2 = parse_equation("x = 5.0").unwrap();
        let mut vars = [0.0];
        let rep = solve_exprs(&mut vars, &[false], &[e1.expr.clone(), e2.expr]);
        assert_eq!(rep.status, Status::Inconsistent);
        assert!(rep.residual > 1.0);

        let e3 = parse_equation("x = 3.0").unwrap();
        let mut vars2 = [0.0];
        let rep2 = solve_exprs(&mut vars2, &[false], &[e1.expr, e3.expr]);
        assert_eq!(rep2.status, Status::OverConstrained);
        assert!(rep2.residual < 1e-12);
        assert!((vars2[0] - 3.0).abs() < 1e-12);
    }

    #[test]
    fn parses_arithmetic_precedence_and_powers() {
        let eq = parse_equation("(x - 1)^2 + (y + 2)^2 = 25").unwrap();
        assert!((eq.expr.eval(&[4.0, 2.0])).abs() < 1e-12);
        let eq2 = parse_equation("hypot(b.x - a.x, b.y - a.y) = 5").unwrap();
        assert!((eq2.expr.eval(&[3.0, 0.0, 4.0, 0.0])).abs() < 1e-12);
        let eq3 = parse_equation("distance(a.x, a.y, b.x, b.y) = 5").unwrap();
        assert!((eq3.expr.eval(&[0.0, 0.0, 3.0, 4.0])).abs() < 1e-12);
    }

    #[test]
    fn rejects_invalid_syntax() {
        for bad in ["", "a = ", " = 1", "a = b = c", "foo(1)", "x^1.5", "x^-1", "1e999", "a. + 1", "a = 1 +"] {
            assert!(parse_equation(bad).is_err(), "expected error for `{bad}`");
        }
    }
}
