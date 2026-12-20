/** @type {import('tailwindcss').Config} */
export default {
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        // The whole surface contract lives here: pure white canvas, a barely-there rail,
        // ink/muted/faint text, and exactly one interaction tone.
        sheet: "#FFFFFF",
        rail: "#FAFAFA",
        hover: "#F3F4F6",
        line: "#F3F4F6",
        // A single very light surface, used once per view to group the numbers that matter.
        panel: "#F9FAFB",
        ink: "#111111",
        body: "#374151",
        muted: "#6B7280",
        faint: "#9CA3AF",
        ok: "#10B981",
        warn: "#F59E0B",
        bad: "#F43F5E",
        // The one chromatic accent: the download series and a proxied connection.
        info: "#2563EB",
      },
      fontFamily: {
        sans: ["Inter", '"Segoe UI Variable"', '"Microsoft YaHei UI"', "sans-serif"],
        mono: ['"Cascadia Mono"', '"JetBrains Mono"', "Consolas", "monospace"],
      },
      transitionDuration: {
        150: "150ms",
      },
    },
  },
  plugins: [],
};
