import type { StudioStore } from "../state/store";
import type { SyncAuthConfig } from "../state/types";

export interface AuthDialogCallbacks {
  onConnect: (config: SyncAuthConfig) => void;
  onDisconnect: () => void;
}

export class AuthDialog {
  readonly element: HTMLDialogElement;
  private readonly store: StudioStore;
  private readonly callbacks: AuthDialogCallbacks;
  private readonly urlInput: HTMLInputElement;
  private readonly tokenInput: HTMLInputElement;
  private readonly branchInput: HTMLInputElement;
  private readonly modeSelect: HTMLSelectElement;
  private readonly errorBox: HTMLDivElement;
  private readonly noticeBox: HTMLDivElement;
  private readonly disconnectBtn: HTMLButtonElement;
  private lastOpen = false;

  constructor(store: StudioStore, callbacks: AuthDialogCallbacks) {
    this.store = store;
    this.callbacks = callbacks;

    const dialog = document.createElement("dialog");
    dialog.className = "studio-dialog auth-dialog";
    dialog.dataset.testid = "auth-dialog";
    dialog.setAttribute("aria-labelledby", "auth-dialog-title");

    const form = document.createElement("form");
    form.className = "dialog-form";
    form.method = "dialog";

    const header = document.createElement("div");
    header.className = "dialog-header";
    const title = document.createElement("h2");
    title.id = "auth-dialog-title";
    title.className = "dialog-title";
    title.textContent = "Sync Server Authentication (BIMS v3)";
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "pane-btn";
    closeBtn.setAttribute("aria-label", "Close authentication dialog");
    closeBtn.textContent = "Close";
    closeBtn.addEventListener("click", () => this.close());
    header.append(title, closeBtn);

    const desc = document.createElement("p");
    desc.className = "dialog-desc";
    desc.textContent =
      "Connect over wss:// (or ws:// for local dev) using the single in-protocol Hello { token?, branch, mode } handshake.";

    this.errorBox = document.createElement("div");
    this.errorBox.className = "dialog-error";
    this.errorBox.dataset.testid = "auth-error";
    this.errorBox.setAttribute("role", "alert");
    this.errorBox.hidden = true;

    this.noticeBox = document.createElement("div");
    this.noticeBox.className = "dialog-notice";
    this.noticeBox.dataset.testid = "checkpoint-reset-notice";
    this.noticeBox.setAttribute("role", "status");
    this.noticeBox.hidden = true;

    const mkField = (
      id: string,
      labelText: string,
      input: HTMLInputElement | HTMLSelectElement,
    ): HTMLLabelElement => {
      const wrap = document.createElement("label");
      wrap.className = "dialog-field";
      wrap.htmlFor = id;
      const span = document.createElement("span");
      span.className = "dialog-label";
      span.textContent = labelText;
      input.id = id;
      input.className = "dialog-input";
      wrap.append(span, input);
      return wrap;
    };

    this.urlInput = document.createElement("input");
    this.urlInput.type = "text";
    this.urlInput.placeholder = "wss://sync.example.com:8443";
    this.urlInput.required = true;
    this.urlInput.dataset.testid = "auth-url";

    this.tokenInput = document.createElement("input");
    this.tokenInput.type = "password";
    this.tokenInput.placeholder = "Optional bearer token";
    this.tokenInput.autocomplete = "off";
    this.tokenInput.dataset.testid = "auth-token";

    this.branchInput = document.createElement("input");
    this.branchInput.type = "text";
    this.branchInput.value = "main";
    this.branchInput.placeholder = "main";
    this.branchInput.dataset.testid = "auth-branch";

    this.modeSelect = document.createElement("select");
    this.modeSelect.dataset.testid = "auth-mode";
    for (const [val, label] of [
      ["live", "Live (persistent)"],
      ["one-shot", "One-shot sync"],
    ] as const) {
      const opt = document.createElement("option");
      opt.value = val;
      opt.textContent = label;
      this.modeSelect.appendChild(opt);
    }

    const actions = document.createElement("div");
    actions.className = "dialog-actions";

    this.disconnectBtn = document.createElement("button");
    this.disconnectBtn.type = "button";
    this.disconnectBtn.className = "pane-btn";
    this.disconnectBtn.dataset.testid = "auth-disconnect";
    this.disconnectBtn.textContent = "Disconnect";
    this.disconnectBtn.addEventListener("click", () => {
      this.callbacks.onDisconnect();
      this.close();
    });

    const cancelBtn = document.createElement("button");
    cancelBtn.type = "button";
    cancelBtn.className = "pane-btn";
    cancelBtn.textContent = "Cancel";
    cancelBtn.addEventListener("click", () => this.close());

    const connectBtn = document.createElement("button");
    connectBtn.type = "submit";
    connectBtn.className = "pane-btn dialog-primary-btn";
    connectBtn.dataset.testid = "auth-connect";
    connectBtn.textContent = "Connect";

    actions.append(this.disconnectBtn, cancelBtn, connectBtn);

    form.append(
      header,
      desc,
      this.errorBox,
      this.noticeBox,
      mkField("auth-url-input", "Server URL", this.urlInput),
      mkField("auth-token-input", "Token", this.tokenInput),
      mkField("auth-branch-input", "Branch", this.branchInput),
      mkField("auth-mode-select", "Session Mode", this.modeSelect),
      actions,
    );

    form.addEventListener("submit", (ev) => {
      ev.preventDefault();
      const url = this.urlInput.value.trim();
      if (!url) return;
      const mode = this.modeSelect.value === "one-shot" ? "one-shot" : "live";
      this.callbacks.onConnect({
        url,
        token: this.tokenInput.value.trim() || undefined,
        branch: this.branchInput.value.trim() || "main",
        mode,
      });
    });

    dialog.addEventListener("cancel", (ev) => {
      ev.preventDefault();
      this.close();
    });

    dialog.appendChild(form);
    this.element = dialog;
  }

  private close(): void {
    this.store.setAuthDialogOpen(false);
  }

  sync(): void {
    const open = this.store.isAuthDialogOpen();
    if (open && !this.lastOpen) {
      const cfg = this.store.getSyncConfig();
      if (cfg) {
        this.urlInput.value = cfg.url;
        this.tokenInput.value = cfg.token ?? "";
        this.branchInput.value = cfg.branch;
        this.modeSelect.value = cfg.mode;
      } else if (!this.urlInput.value) {
        this.branchInput.value = this.store.getActiveBranch();
      }
      if (!this.element.open) {
        this.element.showModal();
      }
    } else if (!open && this.lastOpen) {
      if (this.element.open) {
        this.element.close();
      }
    }
    this.lastOpen = open;

    const err = this.store.getAuthError();
    if (err) {
      this.errorBox.hidden = false;
      this.errorBox.textContent = err.code ? `HTTP ${err.code}: ${err.message}` : err.message;
    } else {
      this.errorBox.hidden = true;
      this.errorBox.textContent = "";
    }

    const notice = this.store.getCheckpointResetNotice();
    if (notice) {
      this.noticeBox.hidden = false;
      this.noticeBox.textContent = notice;
    } else {
      this.noticeBox.hidden = true;
      this.noticeBox.textContent = "";
    }

    this.disconnectBtn.hidden = this.store.getSyncStatus() === "off";
  }
}
