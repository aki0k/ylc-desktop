import type { ApiErrorPayload } from "@/types/api";

export class ApiClientError extends Error {
  readonly status: number;
  readonly payload: ApiErrorPayload;

  constructor(status: number, payload: ApiErrorPayload) {
    super(payload.code);
    this.status = status;
    this.payload = payload;
  }
}

export const apiJson = async <T,>(url: string, init?: RequestInit): Promise<T> => {
  const res = await fetch(url, {
    ...init,
    headers: {
      Accept: "application/json",
      ...(init?.body ? { "Content-Type": "application/json" } : {}),
      ...init?.headers,
    },
  });

  if (res.status === 204 || res.status === 205) {
    return undefined as T;
  }

  if (!res.ok) {
    let errBody: unknown = null;
    try {
      errBody = await res.json();
    } catch {
      errBody = null;
    }
    const errPayload: ApiErrorPayload =
      errBody &&
      typeof errBody === "object" &&
      "code" in errBody &&
      typeof (errBody as { code: unknown }).code === "string"
        ? (errBody as ApiErrorPayload)
        : { code: "unknown" };
    throw new ApiClientError(res.status, errPayload);
  }

  try {
    return (await res.json()) as T;
  } catch {
    throw new ApiClientError(res.status, { code: "response.invalid_json" });
  }
};
