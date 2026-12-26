import { useEffect, useRef } from "react";
import { useTheme } from "../lib/theme";

interface Particle {
  kind: "star" | "snow";
  x: number;
  y: number;
  r: number;
  depth: number;
  phase: number;
  gold?: boolean;
  vy?: number;
  sway?: number;
}

interface TrailPoint {
  x: number;
  y: number;
  life: number;
}

/**
 * Ambient backdrop: drifting snow in daylight, twinkling stars at night, plus a small cursor halo
 * and a faint short trail. The engine honours `prefers-reduced-motion` by painting a static frame
 * once and dropping the animation loop. Everything is pointer-transparent and sits behind the shell.
 */
export function AmbientCanvas() {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const { resolved } = useTheme();
  const dark = resolved === "dark";

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    let width = 0;
    let height = 0;
    let particles: Particle[] = [];
    let trail: TrailPoint[] = [];
    let raf = 0;
    let disposed = false;

    const mouse = { x: -9999, y: -9999, active: false };

    const size = () => {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      width = window.innerWidth;
      height = window.innerHeight;
      canvas.width = width * dpr;
      canvas.height = height * dpr;
      canvas.style.width = `${width}px`;
      canvas.style.height = `${height}px`;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    };

    const seed = () => {
      // Kept sparse on purpose: a full-screen rAF loop with dozens of arcs per frame competes with the
      // WebView2 compositor for the first paint. The look (falling snow / twinkling stars) still reads
      // at half the density, and the reduced-motion path already paints a single static frame.
      const count = dark ? 56 : 40;
      particles = Array.from({ length: count }, () =>
        dark
          ? {
              kind: "star" as const,
              x: Math.random() * width,
              y: Math.random() * height,
              r: 0.5 + Math.random() * 1.5,
              depth: 0.3 + Math.random() * 0.7,
              phase: Math.random() * Math.PI * 2,
              gold: Math.random() < 0.14,
            }
          : {
              kind: "snow" as const,
              x: Math.random() * width,
              y: Math.random() * height,
              r: 0.8 + Math.random() * 1.8,
              depth: 0.4 + Math.random() * 0.6,
              phase: Math.random() * Math.PI * 2,
              vy: 0.18 + Math.random() * 0.35,
              sway: 0.4 + Math.random() * 0.8,
            },
      );
    };

    const paintStatic = () => {
      size();
      seed();
      ctx.clearRect(0, 0, width, height);
      const base = dark ? "250,250,250" : "120,130,145";
      const gold = "212,175,55";
      particles.forEach((p) => {
        ctx.beginPath();
        ctx.arc(p.x, p.y, p.r, 0, Math.PI * 2);
        ctx.fillStyle = p.kind === "star" && p.gold ? `rgba(${gold},.6)` : `rgba(${base},.4)`;
        ctx.fill();
      });
    };

    const gold = "212,175,55";

    // Pre-render the cursor halo once into a sprite instead of allocating a radial gradient every frame.
    const makeHalo = (color: string) => {
      const size = 40;
      const off = document.createElement("canvas");
      off.width = size;
      off.height = size;
      const octx = off.getContext("2d");
      if (!octx) return null;
      const g = octx.createRadialGradient(size / 2, size / 2, 0, size / 2, size / 2, size / 2);
      g.addColorStop(0, color);
      g.addColorStop(1, "rgba(0,0,0,0)");
      octx.fillStyle = g;
      octx.fillRect(0, 0, size, size);
      return off;
    };
    const haloLight = makeHalo("rgba(59,130,246,.07)");
    const haloDark = makeHalo(`rgba(${gold},.10)`);

    const onMove = (event: MouseEvent) => {
      mouse.x = event.clientX;
      mouse.y = event.clientY;
      mouse.active = true;
      trail.push({ x: event.clientX, y: event.clientY, life: 1 });
      if (trail.length > 10) trail.shift();
    };
    const onLeave = () => {
      mouse.active = false;
    };

    const frame = (ts: number) => {
      if (disposed) return;
      ctx.clearRect(0, 0, width, height);
      const base = dark ? "250,250,250" : "120,130,145";

      particles.forEach((p) => {
        if (p.kind === "star") {
          p.y -= 0.1 * p.depth;
          if (p.y < -4) {
            p.y = height + 4;
            p.x = Math.random() * width;
          }
          const twinkle = 0.5 + 0.5 * Math.sin(ts / 900 + p.phase);
          const alpha = (0.22 + 0.5 * twinkle) * p.depth;
          ctx.beginPath();
          ctx.arc(p.x, p.y, p.r, 0, Math.PI * 2);
          ctx.fillStyle = p.gold ? `rgba(${gold},${alpha})` : `rgba(${base},${alpha})`;
          ctx.fill();
        } else {
          p.y += (p.vy ?? 0.2) * p.depth;
          p.x += Math.sin(ts / 1200 + p.phase) * (p.sway ?? 0.5) * 0.15;
          if (p.y > height + 4) {
            p.y = -4;
            p.x = Math.random() * width;
          }
          if (p.x < -4) p.x = width + 4;
          if (p.x > width + 4) p.x = -4;
          const alpha = 0.16 + 0.3 * p.depth;
          ctx.beginPath();
          ctx.arc(p.x, p.y, p.r, 0, Math.PI * 2);
          ctx.fillStyle = dark ? `rgba(${base},${alpha})` : `rgba(148,158,172,${alpha})`;
          ctx.fill();
        }
      });

      if (mouse.active) {
        const sprite = dark ? haloDark : haloLight;
        if (sprite) ctx.drawImage(sprite, mouse.x - 20, mouse.y - 20, 40, 40);
      }

      trail.forEach((p) => {
        p.life -= 0.04;
        if (p.life <= 0) return;
        ctx.beginPath();
        ctx.arc(p.x, p.y, 1.2 * p.life, 0, Math.PI * 2);
        ctx.fillStyle = `rgba(${base},${0.3 * p.life})`;
        ctx.fill();
      });
      trail = trail.filter((p) => p.life > 0);

      raf = requestAnimationFrame(frame);
    };

    if (reduced) {
      paintStatic();
    } else {
      size();
      seed();
      window.addEventListener("resize", size);
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseleave", onLeave);
      raf = requestAnimationFrame(frame);
    }

    return () => {
      disposed = true;
      cancelAnimationFrame(raf);
      window.removeEventListener("resize", size);
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseleave", onLeave);
    };
  }, [dark]);

  return <canvas id="bg-canvas" ref={canvasRef} aria-hidden />;
}
