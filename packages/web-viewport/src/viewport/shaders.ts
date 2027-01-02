// Re-exports single-source shaders generated directly from `crates/bim-shaders`
// (WGSL + naga-transpiled WebGL2 GLSL ES 3.00). ZERO hand-copied shader source lives here.
import { BIM_SHADERS as GENERATED_SHADERS } from "./shaders.generated.js";

export interface BimShaderModule {
  readonly wgsl: string;
  readonly glsl: Readonly<Record<string, string>>;
}

export interface BimShaderManifest {
  readonly version: number;
  readonly glslVersion: string;
  readonly modules: {
    readonly pbr: BimShaderModule;
    readonly shadow: BimShaderModule;
    readonly pick: BimShaderModule;
    readonly cap: BimShaderModule;
    readonly sky: BimShaderModule;
    readonly outline: BimShaderModule;
    readonly composite: BimShaderModule;
  };
}

export const BIM_SHADERS: BimShaderManifest = GENERATED_SHADERS as unknown as BimShaderManifest;
