import { describe, expect, it } from "vitest";
import { isAbsoluteUrl, joinApiUrl, parseFrontendEnv } from "./env";

describe("env helpers", () => {
  it("parses and normalizes values", () => {
    const parsed = parseFrontendEnv({
      VITE_API_BASE_URL: " https://api.example.com/ ",
      VITE_DEFAULT_FLAVOR: " frappe ",
      VITE_DEFAULT_ACCENT: "teal",
    });
    expect(parsed).toEqual({
      apiBaseUrl: "https://api.example.com",
      defaultFlavor: "frappe",
      defaultAccent: "teal",
    });
  });

  it("applies defaults for missing values", () => {
    expect(parseFrontendEnv({})).toEqual({
      apiBaseUrl: "",
      defaultFlavor: "auto",
      defaultAccent: "mauve",
    });
    expect(parseFrontendEnv({ VITE_DEFAULT_FLAVOR: "   " })).toEqual({
      apiBaseUrl: "",
      defaultFlavor: "auto",
      defaultAccent: "mauve",
    });
  });

  it("joins API paths onto empty, relative and absolute bases", () => {
    expect(joinApiUrl("", "/api/meta")).toBe("/api/meta");
    expect(joinApiUrl("", "api/meta")).toBe("/api/meta");
    expect(joinApiUrl("https://api.example.com", "/api/meta")).toBe("https://api.example.com/api/meta");
    expect(joinApiUrl("https://api.example.com/", "api/meta")).toBe("https://api.example.com/api/meta");
    expect(joinApiUrl("https://api.example.com/base/", "/api/meta")).toBe("https://api.example.com/base/api/meta");
    expect(joinApiUrl("/backend", "/api/meta")).toBe("/backend/api/meta");
  });

  it("detects absolute URLs", () => {
    expect(isAbsoluteUrl("https://example.com")).toBe(true);
    expect(isAbsoluteUrl("http://localhost:8080")).toBe(true);
    expect(isAbsoluteUrl("//cdn.example.com/x")).toBe(true);
    expect(isAbsoluteUrl("/api/meta")).toBe(false);
    expect(isAbsoluteUrl("api/meta")).toBe(false);
  });
});
