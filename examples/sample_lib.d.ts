export interface CalcRequest {
  x: number;
  y: number;
  label?: string;
}

export type Mode = "fast" | "accurate";

export declare function formatGreeting(name: string, times: number): string;
export declare function computeScore(a: number, b: number): Promise<number>;
