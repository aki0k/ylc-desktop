declare module "bun:test" {
  interface Matchers<T> {
    toBe(expected: T): void;
    toEqual(expected: unknown): void;
    toBeNull(): void;
    toBeDefined(): void;
    toBeUndefined(): void;
    toBeTruthy(): void;
    toBeFalsy(): void;
    toBeGreaterThan(expected: number): void;
    toBeGreaterThanOrEqual(expected: number): void;
    toBeLessThan(expected: number): void;
    toBeLessThanOrEqual(expected: number): void;
    toContain(expected: unknown): void;
    toHaveLength(expected: number): void;
    toBeCloseTo(expected: number, numDigits?: number): void;
    not: Matchers<T>;
  }

  export const describe: (label: string, fn: () => void) => void;
  export const test: (label: string, fn: () => void | Promise<void>) => void;
  export const it: (label: string, fn: () => void | Promise<void>) => void;
  export const expect: <T>(actual: T) => Matchers<T>;
}
