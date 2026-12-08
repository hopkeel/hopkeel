import { useEffect, useState } from "react";
import { openEditor, requestEditor, setActive } from "../../state/ui";
import { Choice } from "./RouteIcons";
import { STEPS, closeTour, useTour } from "./tourStore";
import "./tour.css";

type Box = { x: number; y: number; w: number; h: number };
const CARD_W = 320;

/** The element a step points at, measured; null when it isn't on screen. */
function measure(sel: string): Box | null {
  const r = document.querySelector(sel)?.getBoundingClientRect();
  return r && r.width > 0 ? { x: r.left, y: r.top, w: r.width, h: r.height } : null;
}

/** Board FirstRunTour: the welcome after first setup, six steps that dim all but what they point at, and "You're set".
 * Skip, Escape and Done close it; the palette's "tour" starts it again. */
export function Tour() {
  const step = useTour((s) => s.step);
  if (step === null) return null;
  if (step === 0) return <Welcome />;
  if (step > STEPS.length) return <Done />;
  return <Step n={step} />;
}

function useEscape() {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && closeTour();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}

function Welcome() {
  useEscape();
  return (
    <div className="tour-veil">
      <section className="tour-card tour-mid" role="dialog" aria-modal="true" aria-labelledby="tour-w-h">
        <h2 id="tour-w-h">Your vault is ready</h2>
        <p>Want a quick look around? It takes about a minute, and you can skip it at any point.</p>
        <div className="tour-row">
          <button type="button" className="btn btn-primary" autoFocus onClick={() => useTour.setState({ step: 1 })}>
            Show me around
          </button>
          <button type="button" className="btn" onClick={closeTour}>
            Not now
          </button>
        </div>
        <p className="dim small">You can start it again from Search or connect: type “tour”.</p>
      </section>
    </div>
  );
}

function Step({ n }: Readonly<{ n: number }>) {
  useEscape();
  const s = STEPS[n - 1];
  const [box, setBox] = useState<Box | null>(null);
  // Measured after the step's element is laid out, and again when the window changes size.
  useEffect(() => {
    if (!s) return;
    const at = () => setBox(measure(s.at));
    at();
    window.addEventListener("resize", at);
    return () => window.removeEventListener("resize", at);
  }, [s]);
  if (!s) return null;
  const pad = 4;
  const card = box
    ? {
        left: Math.max(12, Math.min(box.x, window.innerWidth - CARD_W - 12)),
        top: box.y + box.h + 14 + CARD_W / 2 > window.innerHeight ? Math.max(12, box.y - 200) : box.y + box.h + 14,
      }
    : null;
  return (
    <div className="tour-veil" data-spot={box ? "" : undefined}>
      {box && (
        <div
          className="tour-spot"
          aria-hidden="true"
          style={{ left: box.x - pad, top: box.y - pad, width: box.w + pad * 2, height: box.h + pad * 2 }}
        />
      )}
      <section
        className={card ? "tour-card" : "tour-card tour-mid"}
        style={card ?? undefined}
        role="dialog"
        aria-modal="true"
        aria-labelledby="tour-s-h"
      >
        <span className="dim small">
          {n} of {STEPS.length}
        </span>
        <h2 id="tour-s-h">{s.title}</h2>
        <p>{s.text}</p>
        <div className="tour-row">
          <button type="button" className="link-btn plain" onClick={closeTour}>
            Skip tour
          </button>
          <span className="tour-gap" />
          {n > 1 && (
            <button type="button" className="btn" onClick={() => useTour.setState({ step: n - 1 })}>
              Back
            </button>
          )}
          <button type="button" className="btn btn-primary" autoFocus onClick={() => useTour.setState({ step: n + 1 })}>
            {n === STEPS.length ? "Finish" : "Next"}
          </button>
        </div>
      </section>
    </div>
  );
}

function Done() {
  useEscape();
  const go = (f: () => void) => () => {
    closeTour();
    setActive("hosts");
    f();
  };
  return (
    <div className="tour-veil">
      <section className="tour-card tour-mid tour-done" role="dialog" aria-modal="true" aria-labelledby="tour-d-h">
        <h2 id="tour-d-h">You're set</h2>
        <p>Pick where to start. You can do the others any time.</p>
        <div className="fr-choices">
          <Choice icon="hosts" title="Bring in your hosts" small onClick={go(() => openEditor("import"))}>
            Import the hosts in your SSH config, or add one by hand.
          </Choice>
          <Choice
            icon="people"
            title="Create or join a team vault"
            small
            onClick={go(() => requestEditor({ kind: "vault", mode: "clone" }))}
          >
            Share hosts with your team, or join one with an invite code.
          </Choice>
        </div>
        <div className="tour-row">
          <span className="tour-gap" />
          <button type="button" className="btn btn-primary" autoFocus onClick={closeTour}>
            Done
          </button>
        </div>
      </section>
    </div>
  );
}
