import type { ReactNode } from "react";

export function Dot({
  tone,
  size = 7,
  pulse = false,
}: {
  tone: "ok" | "warn" | "bad" | "idle" | "unknown";
  size?: number;
  /** A slow breath, used only for the one live state on the overview hero. */
  pulse?: boolean;
}) {
  const color =
    tone === "ok"
      ? "bg-ok"
      : tone === "warn"
        ? "bg-warn"
        : tone === "bad"
          ? "bg-bad"
          : "bg-[var(--stroke)]";
  return (
    <span
      aria-hidden
      className={`inline-block shrink-0 rounded-full ${color} ${pulse ? "dot-pulse" : ""}`}
      style={{ width: size, height: size }}
    />
  );
}

/** Clay ghost: soft clay wash with clay text, for ordinary secondary actions. */
export function GhostButton({
  children,
  onClick,
  title,
  disabled,
  danger,
  className = "",
}: {
  children: ReactNode;
  onClick: () => void;
  title?: string;
  disabled?: boolean;
  /** Weakened red wash for destructive / undo flows. */
  danger?: boolean;
  className?: string;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={onClick}
      disabled={disabled}
      className={`btn-ghost ${danger ? "danger" : ""} ${className}`}
    >
      {children}
    </button>
  );
}

/** The one committing action on a form: solid Clay, white text. */
export function PrimaryButton({
  children,
  onClick,
  title,
  disabled,
}: {
  children: ReactNode;
  onClick: () => void;
  title?: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      title={title}
      onClick={onClick}
      disabled={disabled}
      className="btn-primary"
    >
      {children}
    </button>
  );
}

export function IconButton({
  children,
  onClick,
  title,
}: {
  children: ReactNode;
  onClick: () => void;
  title: string;
}) {
  return (
    <button
      type="button"
      title={title}
      aria-label={title}
      onClick={onClick}
      className="reveal flex h-8 w-9 items-center justify-center text-faint hover:text-ink"
    >
      {children}
    </button>
  );
}

export function SectionLabel({ children }: { children: ReactNode }) {
  return <div className="mb-1 text-[11px] tracking-[0.04em] text-faint">{children}</div>;
}

/**
 * Three type sizes, three jobs. `primary` is the number the window exists for (22px, semibold, ink);
 * `secondary` is context the user reads only after the primary one (15px, medium, body); `tertiary`
 * is the same thing for a dense list. A label never gets bolder than the value it labels.
 */
export function Metric({
  label,
  value,
  note,
  title,
  trailing,
  labelTrailing,
  level = "primary",
}: {
  label: string;
  value: string;
  note?: string;
  title?: string;
  trailing?: ReactNode;
  /** A quiet companion for the label row — keeps a 15-character address on one line. */
  labelTrailing?: ReactNode;
  level?: "primary" | "secondary" | "tertiary";
}) {
  const valueClass =
    level === "primary"
      ? "text-[22px] font-semibold leading-none tracking-[-0.01em] tabular-nums text-ink"
      : level === "secondary"
        ? "text-[15px] font-medium leading-tight tabular-nums text-body"
        : "text-[13px] font-medium leading-tight tabular-nums text-body";
  return (
    <div className="min-w-0" title={title}>
      <div className="mb-2 flex items-center gap-1.5">
        <span className="text-[11px] tracking-[0.04em] text-muted">{label}</span>
        {labelTrailing}
      </div>
      <div className="flex min-w-0 items-center gap-2">
        <div className={`truncate ${valueClass}`}>{value}</div>
        {trailing}
      </div>
      {note ? (
        <div className="mt-1.5 truncate text-[11.5px] text-faint" title={note}>
          {note}
        </div>
      ) : null}
    </div>
  );
}

/** A thin pill: a tag, not a badge with a fill. `className` lets a caller allow wrapping for long text. */
export function Tag({
  children,
  tone = "neutral",
  title,
  className,
}: {
  children: ReactNode;
  tone?: "neutral" | "ok" | "warn" | "bad" | "info";
  title?: string;
  className?: string;
}) {
  const style =
    tone === "bad"
      ? "bg-[var(--rose-soft)] text-bad"
      : tone === "warn"
        ? "bg-[var(--amber-soft)] text-warn"
        : tone === "ok"
          ? "bg-[var(--mint-soft)] text-ok"
          : tone === "info"
            ? "bg-[var(--blue-soft)] text-info"
            : "bg-hover text-body";
  return (
    <span className={`pill ${style}${className ? ` ${className}` : ""}`} title={title}>
      {children}
    </span>
  );
}

/** The 10 px country code: a whisper next to a 22 px address, not a second badge. */
export function CodeTag({ children, title }: { children: ReactNode; title?: string }) {
  return (
    <span className="pill-xs" title={title}>
      {children}
    </span>
  );
}

/** Label above a borderless field; only the underline is drawn, so no box ever sits on the canvas. */
export function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: ReactNode;
}) {
  return (
    <label className="block min-w-0">
      <div className="mb-1 flex items-baseline justify-between gap-2">
        <span className="text-[11px] tracking-[0.04em] text-faint">{label}</span>
        {hint ? <span className="truncate text-[11px] tabular-nums text-faint">{hint}</span> : null}
      </div>
      {children}
    </label>
  );
}

export const inputClass =
  "h-8 w-full border-0 border-b bg-transparent px-0 text-[13px] text-ink outline-none transition-colors duration-150 ease-out placeholder:text-faint focus:border-ink";
export const monoInputClass = `${inputClass} font-mono text-[12.5px] tabular-nums`;

/** Two or three mutually exclusive choices; the selected one is solid Clay. */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
  disabled,
}: {
  value: T;
  options: { id: T; label: string }[];
  onChange: (next: T) => void;
  disabled?: boolean;
}) {
  return (
    <div className="inline-flex items-center gap-0.5 rounded-full p-[3px]" style={{ background: "var(--card)" }}>
      {options.map((option) => {
        const active = option.id === value;
        return (
          <button
            key={option.id}
            type="button"
            disabled={disabled}
            aria-pressed={active}
            onClick={() => {
              if (!active) onChange(option.id);
            }}
            className={[
              "inline-flex h-7 items-center rounded-full px-3 text-[12px] transition-colors duration-150 ease-out",
              active ? "seg-active font-semibold" : "text-muted hover:text-ink",
              disabled ? "cursor-default opacity-60" : "",
            ].join(" ")}
          >
            {option.label}
          </button>
        );
      })}
    </div>
  );
}

/** A switch that fills Clay when on; the knob stays white. */
export function Toggle({
  checked,
  onChange,
  label,
  disabled,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={[
        "relative h-6 w-[42px] shrink-0 rounded-full transition-colors duration-150 ease-out",
        checked ? "toggle-on" : "bg-[var(--stroke)]",
        disabled ? "cursor-default opacity-60" : "",
      ].join(" ")}
    >
      <span
        className="absolute top-[3px] h-[18px] w-[18px] rounded-full bg-white transition-all duration-150 ease-out"
        style={{ left: checked ? 21 : 3 }}
      />
    </button>
  );
}

/** A small rotating spinner for a real in-flight action; never paired with a timer-based "busy" label. */
export function Spinner({ size = 12 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 12 12"
      fill="none"
      aria-hidden
      className="animate-spin shrink-0"
    >
      <circle cx="6" cy="6" r="4.5" stroke="currentColor" strokeOpacity="0.25" strokeWidth="1.4" />
      <path
        d="M10.5 6a4.5 4.5 0 0 0-4.5-4.5"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function SearchBox({
  value,
  onChange,
  placeholder,
}: {
  value: string;
  onChange: (next: string) => void;
  placeholder: string;
}) {
  return (
    <div className="flex h-9 min-w-0 items-center gap-2 rounded-full border border-line bg-[var(--row-hover)] px-3.5 transition-colors duration-150 ease-out focus-within:border-[var(--clay)]">
      <svg width="12" height="12" viewBox="0 0 12 12" fill="none" aria-hidden className="shrink-0 text-faint">
        <circle cx="5.2" cy="5.2" r="3.6" stroke="currentColor" strokeWidth="1.1" />
        <path d="M8 8l2.6 2.6" stroke="currentColor" strokeWidth="1.1" strokeLinecap="round" />
      </svg>
      <input
        value={value}
        onChange={(event) => onChange(event.target.value)}
        placeholder={placeholder}
        className="h-full w-full min-w-0 border-0 bg-transparent text-[13px] text-ink outline-none placeholder:text-faint"
      />
    </div>
  );
}

/**
 * A line and nothing else: no grid, no axis, no fill. Two series share one scale so ↓ and ↑ stay
 * comparable; when there are fewer than two samples it draws nothing at all.
 *
 * Two restrained colours instead of ink and a grey: at 40 px tall, a black line beside a #D1D5DB one
 * reads as one line and its shadow. Blue is downspeed, green is upspeed, and neither is saturated.
 */
export function Sparkline({
  down,
  up,
  height = 40,
}: {
  down: number[];
  up: number[];
  height?: number;
}) {
  const length = Math.max(down.length, up.length);
  if (length < 2) return null;
  const peak = Math.max(...down, ...up, 1);
  const path = (series: number[]) => {
    if (series.length < 2) return "";
    const step = 100 / (series.length - 1);
    return series
      .map((value, index) => {
        const x = index * step;
        const y = height - (Math.max(0, value) / peak) * (height - 2) - 1;
        return `${index === 0 ? "M" : "L"}${x.toFixed(2)} ${y.toFixed(2)}`;
      })
      .join(" ");
  };
  return (
    <svg
      viewBox={`0 0 100 ${height}`}
      preserveAspectRatio="none"
      className="w-full"
      style={{ height }}
      aria-hidden
    >
      <path d={path(up)} fill="none" stroke="#10B981" strokeWidth="1.1" vectorEffect="non-scaling-stroke" />
      <path d={path(down)} fill="none" stroke="#3B82F6" strokeWidth="1.3" vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

/**
 * A latency line for the quality page: the same "line and nothing else" rule, but with the vertical
 * scale stated in the y domain instead of drawn as gridlines, and gaps left as gaps — a sample that
 * did not exist is not a zero.
 */
export function SeriesChart({
  series,
  height = 96,
  color = "#2563EB",
  ceiling,
}: {
  series: { value: number; present: boolean }[];
  height?: number;
  color?: string;
  ceiling?: number;
}) {
  if (series.length < 2) return null;
  // Floor the vertical scale at 10 ms: a 0–2 ms flat line must not be stretched into a jagged spike.
  const peak = Math.max(ceiling ?? 0, ...series.filter((point) => point.present).map((p) => p.value), 10);
  const stepX = 100 / (series.length - 1);
  let drawing = false;
  const segments: string[] = [];
  series.forEach((point, index) => {
    if (!point.present) {
      drawing = false;
      return;
    }
    const x = index * stepX;
    // 4 px of headroom: a flat series at its own peak must not sit on the top edge of the box.
    const y = 4 + (1 - Math.max(0, point.value) / peak) * (height - 8);
    segments.push(`${drawing ? "L" : "M"}${x.toFixed(2)} ${y.toFixed(2)}`);
    drawing = true;
  });
  return (
    <svg
      viewBox={`0 0 100 ${height}`}
      preserveAspectRatio="none"
      className="w-full"
      style={{ height }}
      aria-hidden
    >
      <path d={segments.join(" ")} fill="none" stroke={color} strokeWidth="1.4" vectorEffect="non-scaling-stroke" />
    </svg>
  );
}
