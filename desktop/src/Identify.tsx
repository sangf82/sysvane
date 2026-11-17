/** Page of the small window the shell opens on one monitor (`index.html?identify=N`): the display number, nothing else. */
export default function Identify() {
  const n = new URLSearchParams(location.search).get("identify");
  return (
    <main style={{ height: "100%", display: "grid", placeItems: "center", font: "600 120px/1 Inter Variable, system-ui, sans-serif", color: "light-dark(#171717, #ededed)", border: "2px solid light-dark(#d4d4d4, #3a3a3a)", boxSizing: "border-box", userSelect: "none" }}>
      {n}
    </main>
  );
}
