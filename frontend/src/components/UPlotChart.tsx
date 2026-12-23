import { createEffect, createMemo, onCleanup, onMount } from "solid-js";
import uPlot from "uplot";
import "uplot/dist/uPlot.min.css";

function cssVar(name: string, fallback: string): string {
  if (typeof window === "undefined") return fallback;
  const v = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  return v || fallback;
}

/** Canvas cannot resolve CSS var() colors, so substitute them with computed values. */
export function resolveCssColor(input: string): string {
  if (!input.includes("var(")) return input;
  return input.replace(/var\((--[A-Za-z0-9-]+)(?:\s*,\s*([^)]+))?\)/g, (_m, name: string, fallback?: string) => {
    const v = cssVar(name, "");
    if (v) return v;
    return fallback ? resolveCssColor(fallback.trim()) : "#888888";
  });
}

export interface UPlotChartProps {
  data: uPlot.AlignedData;
  series: uPlot.Series[];
  height?: number;
  /** Change this to force a repaint with fresh CSS variables (theme switch). */
  themeKey?: string;
  yFormat?: (value: number) => string;
  xFormat?: (value: number) => string;
  legend?: boolean;
  bands?: uPlot.Band[];
}

export function UPlotChart(props: UPlotChartProps): any {
  let container!: HTMLDivElement;
  let chart: uPlot | null = null;

  const build = () => {
    if (!container) return;
    const width = Math.max(240, Math.floor(container.clientWidth) || 600);
    const height = props.height ?? 220;
    const text = cssVar("--text-muted", "#a6adc8");
    const faint = cssVar("--text-faint", "#6c7086");
    const grid = cssVar("--surface1", "#313244");
    const bg = cssVar("--bg-mantle", "#181825");
    const accent = cssVar("--accent", "#cba6f7");

    chart?.destroy();
    const options: uPlot.Options = {
      width,
      height,
      padding: [14, 10, 0, 0],
      legend: { show: props.legend ?? props.series.length > 1 },
      cursor: {
        drag: { x: false, y: false, setScale: false },
        points: { size: 6, width: 1 },
      },
      scales: {
        x: { time: true },
        y: {
          auto: true,
          range: (_u, min, max) => {
            const lo = Math.min(0, min);
            const hi = max <= min ? min + 1 : max;
            return [lo, hi * 1.12];
          },
        },
      },
      axes: [
        {
          stroke: faint,
          grid: { stroke: grid, width: 1, dash: [2, 4] },
          ticks: { stroke: grid, width: 1, size: 4 },
          font: "11px Inter, sans-serif",
          values: (_u, splits) =>
            splits.map((v) => {
              if (props.xFormat) return props.xFormat(v);
              const d = new Date(v * 1000);
              return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
            }),
        },
        {
          stroke: text,
          grid: { stroke: grid, width: 1, dash: [2, 4] },
          ticks: { stroke: grid, width: 1, size: 4 },
          font: "11px 'JetBrains Mono', monospace",
          size: 58,
          values: (_u, splits) => splits.map((v) => (props.yFormat ? props.yFormat(v) : String(Math.round(v * 100) / 100))),
        },
      ],
      series: [
        { value: (_u, v) => (v == null ? "—" : new Date(v * 1000).toLocaleTimeString()) },
        ...props.series.map((s) => {
          const stroke = typeof s.stroke === "string" ? resolveCssColor(s.stroke) : s.stroke ?? accent;
          const fill = typeof s.fill === "string" ? resolveCssColor(s.fill) : s.fill;
          return {
            width: 2,
            points: { show: false },
            ...s,
            stroke,
            fill,
          };
        }),
      ],
      bands: props.bands,
    };
    try {
      chart = new uPlot(options, props.data, container);
    } catch {
      chart = null;
    }
    container.style.setProperty("--uplot-bg", bg);
  };

  createEffect(() => {
    // Track reactive inputs.
    props.data;
    props.series;
    props.height;
    props.themeKey;
    props.legend;
    build();
  });

  onMount(() => {
    let raf = 0;
    const ro = new ResizeObserver(() => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => {
        if (!chart || !container) return;
        const w = Math.max(240, Math.floor(container.clientWidth));
        if (w > 0 && Math.abs(chart.width - w) > 2) chart.setSize({ width: w, height: props.height ?? 220 });
      });
    });
    ro.observe(container);
    onCleanup(() => {
      cancelAnimationFrame(raf);
      ro.disconnect();
      chart?.destroy();
      chart = null;
    });
  });

  return <div ref={container} class="uplot-host w-full min-w-0" style={{ height: `${props.height ?? 220}px` }} />;
}

export function sparklinePoints(values: number[], width: number, height: number): string {
  if (values.length === 0) return "";
  if (values.length === 1) {
    const y = height / 2;
    return `0,${y} ${width},${y}`;
  }
  const max = Math.max(...values);
  const min = Math.min(...values);
  const span = max - min || 1;
  const pad = 2;
  return values
    .map((v, i) => {
      const x = (i / (values.length - 1)) * width;
      const y = height - pad - ((v - min) / span) * (height - pad * 2);
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
}

export function Sparkline(props: { values: number[]; height?: number; color?: string }): any {
  const w = 120;
  const h = () => props.height ?? 28;
  const pts = createMemo(() => sparklinePoints(props.values, w, h()));
  const color = () => props.color ?? "var(--accent)";
  const area = createMemo(() => {
    const p = pts();
    const vals = props.values;
    if (!p || vals.length < 2) return "";
    const min = Math.min(...vals);
    const max = Math.max(...vals);
    if (max === min) return "";
    return `0,${h()} ${p} ${w},${h()}`;
  });
  return (
    <svg class="sparkline" viewBox={`0 0 ${w} ${h()}`} preserveAspectRatio="none" aria-hidden="true">
      <polygon points={area()} fill={color()} opacity="0.12" />
      <polyline points={pts()} fill="none" stroke={color()} stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" vector-effect="non-scaling-stroke" />
    </svg>
  );
}

