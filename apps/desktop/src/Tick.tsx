/** A tick drawn in one stroke; the ring or button it stands in fills behind it. */
export function Tick() {
  return (
    <svg className="tick" viewBox="0 0 24 24" aria-hidden="true">
      <path className="tick-stroke" pathLength={1} d="M5.5 12.5l4.2 4.2 8.8-9.2" />
    </svg>
  );
}
