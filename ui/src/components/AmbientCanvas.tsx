/**
 * AmbientCanvas — retired in v6.0 B3.
 *
 * The drifting snow, the night stars and the cursor halo only read well through a translucent shell: on a
 * solid Cosmin card they become noise behind the text. The particle engine is therefore deleted, not merely
 * hidden, and the canvas is a flat warm (or night) colour. The component stays exported as a no-op so
 * `App.tsx` keeps one stable mount point in case a future design wants ambience back.
 */
export function AmbientCanvas() {
  return null;
}
