export interface SolarAngles {
    readonly azimuthTrueDeg: number;
    readonly azimuthModelDeg: number;
    readonly elevationDeg: number;
    readonly apparentElevationDeg: number;
    readonly declinationDeg: number;
    readonly equationOfTimeMin: number;
}
export declare function parseIso8601UnixSecs(input: string): number;
export declare function solarPositionIso(iso: string, latitudeDeg?: number, longitudeDeg?: number, trueNorthAngleRad?: number): SolarAngles;
