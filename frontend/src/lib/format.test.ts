import { describe, expect, it } from "vitest";
import {
  deriveAppName,
  detectUploadKind,
  formatBytes,
  formatDuration,
  formatMs,
  isValidAppName,
  publicPortWarning,
  validPort,
} from "./format";
import { appPath, isAppTab, parseRoute } from "./router";
import { parseApiError, buildHeaders, setCsrfToken, filenameFromDisposition } from "./api";
import { parseSseChunk, parseSseFrame } from "./sse";

describe("format helpers", () => {
  it("formats bytes", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1023)).toBe("1023 B");
    expect(formatBytes(1024)).toBe("1.0 KiB");
    expect(formatBytes(1536)).toBe("1.5 KiB");
    expect(formatBytes(5 * 1024 * 1024)).toBe("5.0 MiB");
  });

  it("formats durations and latencies", () => {
    expect(formatDuration(null)).toBe("—");
    expect(formatDuration(45)).toBe("45s");
    expect(formatDuration(125)).toBe("2m 5s");
    expect(formatDuration(3725)).toBe("1h 2m");
    expect(formatDuration(90000)).toBe("1d 1h");
    expect(formatMs(0.5)).toBe("0.50 ms");
    expect(formatMs(12.4)).toBe("12 ms");
    expect(formatMs(1500)).toBe("1.50 s");
  });

  it("warns when a public port is outside the range", () => {
    expect(publicPortWarning(8080, [8000, 9000])).toBeNull();
    expect(publicPortWarning(9000, [8000, 9000])).toBeNull();
    expect(publicPortWarning(80, [8000, 9000])).toMatch(/outside the public range 8000–9000/);
    expect(publicPortWarning(9500, [8000, 9000])).toMatch(/9500/);
    expect(publicPortWarning(null, [8000, 9000])).toBeNull();
  });

  it("validates ports and app names", () => {
    expect(validPort(8080)).toBe(true);
    expect(validPort(0)).toBe(false);
    expect(validPort(65536)).toBe(false);
    expect(validPort(80.5)).toBe(false);
    expect(isValidAppName("my-app_1.2")).toBe(true);
    expect(isValidAppName("-bad")).toBe(false);
    expect(isValidAppName("has space")).toBe(false);
  });

  it("detects archive upload kinds", () => {
    expect(detectUploadKind("app.tar.gz")).toBe("archive");
    expect(detectUploadKind("APP.ZIP")).toBe("archive");
    expect(detectUploadKind("bundle.tgz")).toBe("archive");
    expect(detectUploadKind("server")).toBe("executable");
    expect(detectUploadKind("server.bin")).toBe("executable");
  });

  it("derives app names from filenames", () => {
    expect(deriveAppName("My Server.tar.gz")).toBe("my-server");
    expect(deriveAppName("/tmp/foo/hello_world")).toBe("hello-world");
    expect(deriveAppName("app.exe")).toBe("app");
    expect(deriveAppName(".hidden")).toBe("hidden");
    expect(deriveAppName("!!!")).toBe("app");
  });
});

describe("router", () => {
  it("parses routes and tabs", () => {
    expect(parseRoute("/").name).toBe("overview");
    expect(parseRoute("/apps/new").name).toBe("new-app");
    expect(parseRoute("/import/systemd").name).toBe("not-found");
    expect(parseRoute("/settings").name).toBe("settings");
    const app = parseRoute("/apps/abc123", "?tab=logs");
    expect(app).toMatchObject({ name: "app", id: "abc123", tab: "logs" });
    const fallback = parseRoute("/apps/abc123", "?x=1&tab=bogus");
    expect(fallback).toMatchObject({ name: "app", id: "abc123", tab: "overview" });
    expect(parseRoute("/apps/a%20b").name).toBe("app");
    expect(parseRoute("/nope").name).toBe("not-found");
  });

  it("builds app paths and validates tabs", () => {
    expect(appPath("abc")).toBe("/apps/abc");
    expect(appPath("abc", "overview")).toBe("/apps/abc");
    expect(appPath("abc", "deploys")).toBe("/apps/abc?tab=deploys");
    expect(isAppTab("metrics")).toBe(true);
    expect(isAppTab("nope")).toBe(false);
  });
});

describe("api helpers", () => {
  it("parses error envelopes and fallbacks", () => {
    const err = parseApiError(409, JSON.stringify({ error: { code: "conflict", message: "Name exists", details: { field: "name" } } }));
    expect(err.status).toBe(409);
    expect(err.code).toBe("conflict");
    expect(err.message).toBe("Name exists");
    expect(err.details).toEqual({ field: "name" });

    const plain = parseApiError(500, "boom");
    expect(plain.code).toBe("internal_error");
    expect(plain.message).toBe("boom");

    const empty = parseApiError(502, "");
    expect(empty.code).toBe("internal_error");
    expect(empty.message).toContain("502");

    const network = parseApiError(0, "");
    expect(network.code).toBe("network_error");
  });

  it("adds CSRF header only to mutating requests", () => {
    setCsrfToken("csrf-123");
    expect(buildHeaders("GET")["X-CSRF-Token"]).toBeUndefined();
    expect(buildHeaders("POST")["X-CSRF-Token"]).toBe("csrf-123");
    expect(buildHeaders("PUT")["X-CSRF-Token"]).toBe("csrf-123");
    expect(buildHeaders("DELETE")["X-CSRF-Token"]).toBe("csrf-123");
    expect(buildHeaders("POST", { bearer: "kriel_abc" })["Authorization"]).toBe("Bearer kriel_abc");
    expect(buildHeaders("POST", { bearer: "kriel_abc" })["X-CSRF-Token"]).toBeUndefined();
    expect(buildHeaders("POST", { body: { a: 1 } })["Content-Type"]).toBe("application/json");
    setCsrfToken(null);
  });

  it("parses content-disposition filenames", () => {
    expect(filenameFromDisposition('attachment; filename="app.env"')).toBe("app.env");
    expect(filenameFromDisposition("attachment; filename*=UTF-8''my%20app.env")).toBe("my app.env");
    expect(filenameFromDisposition(null)).toBeNull();
  });
});

describe("sse parser", () => {
  it("parses frames and keeps the incomplete remainder", () => {
    const chunk = 'event: snapshot\ndata: {"a":1}\n\nevent: log\ndata: {"line":"hi"}\n\ndata: partial';
    const { frames, rest } = parseSseChunk(chunk);
    expect(frames).toEqual([
      { event: "snapshot", data: '{"a":1}', id: undefined },
      { event: "log", data: '{"line":"hi"}', id: undefined },
    ]);
    expect(rest).toBe("data: partial");
  });

  it("handles comments, CRLF, ids and multiline data", () => {
    expect(parseSseFrame(": ping")).toBeNull();
    const frame = parseSseFrame("id: 7\nretry: 1000\nevent: ready\ndata: line1\ndata: line2");
    expect(frame).toEqual({ event: "ready", data: "line1\nline2", id: "7" });
    const { frames } = parseSseChunk("event: ready\r\ndata: {}\r\n\r\n");
    expect(frames).toEqual([{ event: "ready", data: "{}", id: undefined }]);
    expect(parseSseFrame("data: no-event")).toEqual({ event: "message", data: "no-event", id: undefined });
  });
});
