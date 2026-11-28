// A small sign that the app is working something out: one line that is a
// circle, opens out into an infinity sign, and closes back into the circle,
// over and over. It is drawn in the colour of the text around it and sized
// by its class (styles.css, `.morph-loader`).
//
// The idea is the "morphing infinity" loader of Loading UI
// (loading-ui.com); the shapes and the timing here are the app's own.

/** The circle: four quarter turns, from the top, clockwise. */
const CIRCLE =
  "M12 8C14.21 8 16 9.79 16 12C16 14.21 14.21 16 12 16C9.79 16 8 14.21 8 12C8 9.79 9.79 8 12 8Z";

/** The infinity sign, in the same four strokes: the circle's top and bottom
 *  meet in the middle and its sides are drawn out into the two loops, so the
 *  line crosses itself there without a corner. */
const INFINITY =
  "M12 12C14.4 9.4 19.5 8.1 19.5 12C19.5 15.9 14.4 14.6 12 12C9.6 9.4 4.5 8.1 4.5 12C4.5 15.9 9.6 14.6 12 12Z";

/** Once round: rest as a circle, open out, rest as the sign, close up. */
const SECONDS = 2.6;

export function MorphLoader({ className }: { className?: string }) {
  // Someone who has asked for less motion gets the sign, still.
  const still = typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  return (
    <svg
      className={`morph-loader${className ? ` ${className}` : ""}`}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={still ? INFINITY : CIRCLE}>
        {!still && (
          <animate
            attributeName="d"
            dur={`${SECONDS}s`}
            repeatCount="indefinite"
            values={[CIRCLE, CIRCLE, INFINITY, INFINITY, CIRCLE].join(";")}
            keyTimes="0;0.12;0.5;0.62;1"
            calcMode="spline"
            keySplines="0 0 1 1;0.65 0 0.35 1;0 0 1 1;0.65 0 0.35 1"
          />
        )}
      </path>
    </svg>
  );
}
