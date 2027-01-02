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
export declare const BIM_SHADERS: BimShaderManifest;
