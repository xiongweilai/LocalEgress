/** @type {import('tailwindcss').Config} */
export default {
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        // Every semantic surface resolves to a CSS variable that flips with the
        // `data-theme` attribute on <html>, so the whole existing UI re-themes
        // without per-view dark classes.
        sheet: "var(--bg)",
        rail: "var(--nav-bg)",
        hover: "var(--row-hover)",
        line: "var(--stroke)",
        panel: "var(--card)",
        ink: "var(--ink)",
        body: "var(--body)",
        muted: "var(--muted)",
        faint: "var(--faint)",
        ok: "var(--ok)",
        warn: "var(--warn)",
        bad: "var(--bad)",
        info: "var(--blue)",
        // Claude Clay: the one interaction accent for ordinary controls.
        clay: "var(--clay)",
        "clay-hover": "var(--clay-hover)",
        "clay-soft": "var(--clay-soft)",
        onclay: "var(--on-clay)",
      },
      fontFamily: {
        sans: [
          '"Soho Sans"',
          "Inter",
          "-apple-system",
          "BlinkMacSystemFont",
          '"Segoe UI Variable"',
          '"Segoe UI"',
          '"PingFang SC"',
          '"Microsoft YaHei UI"',
          "sans-serif",
        ],
        mono: ['"Cascadia Mono"', '"JetBrains Mono"', "Consolas", "monospace"],
      },
      transitionDuration: {
        150: "150ms",
      },
    },
  },
  plugins: [],
};
