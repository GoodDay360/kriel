import { apiUrl } from "./env";
import type { ErrorEnvelope, UploadInfo } from "./types";

export class ApiError extends Error {
  status: number;
  code: string;
  details: unknown;

  constructor(status: number, code: string, message: string, details?: unknown) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
    this.details = details;
  }
}

export function parseApiError(status: number, bodyText: string): ApiError {
  let code = status === 0 ? "network_error" : "internal_error";
  let message = status === 0 ? "Network request failed" : `Request failed with status ${status}`;
  let details: unknown;
  if (bodyText) {
    try {
      const parsed = JSON.parse(bodyText) as Partial<ErrorEnvelope>;
      if (parsed.error && typeof parsed.error === "object") {
        code = parsed.error.code || code;
        message = parsed.error.message || message;
        details = parsed.error.details;
      }
    } catch {
      const trimmed = bodyText.trim();
      if (trimmed && trimmed.length < 300 && !trimmed.startsWith("<")) message = trimmed;
    }
  }
  return new ApiError(status, code, message, details);
}

export function errorMessage(err: unknown): string {
  if (err instanceof ApiError) return err.message;
  if (err instanceof Error) return err.message;
  return String(err);
}

// ---- CSRF token and unauthorized handling ----
let csrfToken: string | null = null;
let unauthorizedHandler: (() => void) | null = null;

export function setCsrfToken(token: string | null): void {
  csrfToken = token;
}

export function getCsrfToken(): string | null {
  return csrfToken;
}

export function setUnauthorizedHandler(handler: (() => void) | null): void {
  unauthorizedHandler = handler;
}

const MUTATING = new Set(["POST", "PUT", "PATCH", "DELETE"]);

export interface RequestOptions {
  method?: string;
  /** JSON request body. */
  body?: unknown;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  /** Currently unused for session cookie auth; reserved for API token calls. */
  bearer?: string;
  /** Skip the global 401 handler (used by auth endpoints). */
  skipAuthHandler?: boolean;
  /** Response type. Defaults to "auto" (JSON if parseable, else text). */
  responseType?: "auto" | "text" | "json";
}

/** Build headers for a request, including CSRF for mutating calls. */
export function buildHeaders(method: string, opts: { body?: unknown; headers?: Record<string, string>; bearer?: string } = {}): Record<string, string> {
  const headers: Record<string, string> = { Accept: "application/json" };
  if (opts.body !== undefined && !(opts.body instanceof FormData) && !(opts.body instanceof Blob)) {
    headers["Content-Type"] = "application/json";
  }
  if (opts.bearer) {
    headers["Authorization"] = `Bearer ${opts.bearer}`;
  } else if (MUTATING.has(method.toUpperCase()) && csrfToken) {
    headers["X-CSRF-Token"] = csrfToken;
  }
  return { ...headers, ...(opts.headers ?? {}) };
}

/** Low-level fetch with credentials and uniform error handling. */
export async function requestRaw(path: string, opts: RequestOptions = {}): Promise<Response> {
  const method = (opts.method ?? "GET").toUpperCase();
  const url = /^(https?:)?\/\//i.test(path) ? path : apiUrl(path);
  let res: Response;
  try {
    res = await fetch(url, {
      method,
      credentials: "include",
      headers: buildHeaders(method, opts),
      body: opts.body === undefined ? undefined : opts.body instanceof FormData || opts.body instanceof Blob ? opts.body : JSON.stringify(opts.body),
      signal: opts.signal,
    });
  } catch (err) {
    if ((err as Error)?.name === "AbortError") throw err;
    throw new ApiError(0, "network_error", "Could not reach the Kriel backend. Check that it is running and reachable.", err);
  }
  if (res.status === 401 && !opts.skipAuthHandler) {
    unauthorizedHandler?.();
  }
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    throw parseApiError(res.status, text);
  }
  return res;
}

export async function request<T>(path: string, opts: RequestOptions = {}): Promise<T> {
  const res = await requestRaw(path, opts);
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  if (!text) return undefined as T;
  if (opts.responseType === "text") return text as unknown as T;
  if (opts.responseType === "json") {
    try {
      return JSON.parse(text) as T;
    } catch {
      throw new ApiError(res.status, "bad_response", "Invalid JSON response from server");
    }
  }
  const trimmed = text.trimStart();
  if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
    try {
      return JSON.parse(text) as T;
    } catch {
      /* fall through to plain text */
    }
  }
  return text as unknown as T;
}

export const api = {
  get<T>(path: string, opts?: RequestOptions) {
    return request<T>(path, { ...opts, method: "GET" });
  },
  post<T>(path: string, body?: unknown, opts?: RequestOptions) {
    return request<T>(path, { ...opts, method: "POST", body });
  },
  put<T>(path: string, body?: unknown, opts?: RequestOptions) {
    return request<T>(path, { ...opts, method: "PUT", body });
  },
  patch<T>(path: string, body?: unknown, opts?: RequestOptions) {
    return request<T>(path, { ...opts, method: "PATCH", body });
  },
  del<T>(path: string, body?: unknown, opts?: RequestOptions) {
    return request<T>(path, { ...opts, method: "DELETE", body });
  },
};

// ---- Uploads with progress (XMLHttpRequest) ----

export interface UploadOptions {
  kind: "executable" | "archive";
  filename?: string;
  onProgress?: (loaded: number, total: number) => void;
  signal?: AbortSignal;
}

export function uploadDeploy(file: File, opts: UploadOptions): Promise<UploadInfo> {
  const filename = opts.filename ?? file.name;
  const params = new URLSearchParams({ filename, kind: opts.kind });
  const url = apiUrl(`/api/deploys/upload?${params.toString()}`);
  return new Promise<UploadInfo>((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("POST", url, true);
    xhr.withCredentials = true;
    xhr.setRequestHeader("Accept", "application/json");
    if (csrfToken) xhr.setRequestHeader("X-CSRF-Token", csrfToken);

    const form = new FormData();
    form.append("file", file, filename);
    form.append("kind", opts.kind);
    form.append("filename", filename);

    const onAbort = () => xhr.abort();
    opts.signal?.addEventListener("abort", onAbort);
    const cleanup = () => opts.signal?.removeEventListener("abort", onAbort);

    xhr.upload.onprogress = (ev) => {
      if (ev.lengthComputable) opts.onProgress?.(ev.loaded, ev.total);
    };
    xhr.onload = () => {
      cleanup();
      const text = xhr.responseText || "";
      if (xhr.status >= 200 && xhr.status < 300) {
        try {
          resolve(JSON.parse(text) as UploadInfo);
        } catch {
          reject(new ApiError(xhr.status, "bad_response", "Invalid upload response from server"));
        }
      } else {
        if (xhr.status === 401) unauthorizedHandler?.();
        reject(parseApiError(xhr.status, text));
      }
    };
    xhr.onerror = () => {
      cleanup();
      reject(new ApiError(0, "network_error", "Upload failed: network error"));
    };
    xhr.onabort = () => {
      cleanup();
      reject(new ApiError(0, "aborted", "Upload cancelled"));
    };
    xhr.send(form);
  });
}

// ---- Downloads ----

export function filenameFromDisposition(header: string | null): string | null {
  if (!header) return null;
  const star = /filename\*=UTF-8''([^;]+)/i.exec(header);
  if (star) {
    try {
      return decodeURIComponent(star[1].trim().replace(/^"|"$/g, ""));
    } catch {
      /* fall through */
    }
  }
  const plain = /filename="?([^";]+)"?/i.exec(header);
  return plain ? plain[1].trim() : null;
}

export async function downloadFile(path: string, fallbackName: string): Promise<void> {
  const res = await requestRaw(path, { method: "GET" });
  const blob = await res.blob();
  const name = filenameFromDisposition(res.headers.get("Content-Disposition")) ?? fallbackName;
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.style.display = "none";
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
