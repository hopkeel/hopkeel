import { Component, Fragment, createRef, type ReactNode } from "react";
import { Icon } from "./icons";

type Props = Readonly<{
  children: ReactNode;
  /** Element to focus after Reload panel (a tab); otherwise the first focusable element of the reloaded panel. */
  focusId?: string;
  /** Called once when the panel crashes, e.g. to mark its session closed: the unmounted view ended it. */
  onCrash?: () => void;
  /** Called on Reload panel before the subtree remounts, e.g. to reconnect that session. */
  onReload?: () => void;
  /** Shown instead of the Reload panel card (a small part such as a region subtitle; `null` shows nothing). */
  fallback?: ReactNode;
}>;
type State = { failed: boolean; generation: number };

const FOCUSABLE = 'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])';

/** Keeps one panel's render error from blanking the app (R-16). Reload panel remounts the subtree. */
export class PanelBoundary extends Component<Props, State> {
  override state: State = { failed: false, generation: 0 };
  private readonly fallback = createRef<HTMLDivElement>();
  /** The fallback's parent, kept across the reload so focus can return into the panel. */
  private host: HTMLElement | null = null;
  private reloaded = false;

  static getDerivedStateFromError(): Partial<State> {
    return { failed: true };
  }

  override componentDidCatch() {
    this.props.onCrash?.();
  }

  override componentDidUpdate() {
    if (!this.reloaded) return;
    this.reloaded = false;
    const byId = this.props.focusId ? document.getElementById(this.props.focusId) : null;
    (byId ?? this.host?.querySelector<HTMLElement>(FOCUSABLE))?.focus();
  }

  private reload = () => {
    this.host = this.fallback.current?.parentElement ?? null;
    this.reloaded = true;
    this.props.onReload?.();
    this.setState((s) => ({ failed: false, generation: s.generation + 1 }));
  };

  override render() {
    const { failed, generation } = this.state;
    if (!failed) return <Fragment key={generation}>{this.props.children}</Fragment>;
    if (this.props.fallback !== undefined) return this.props.fallback;
    return (
      <div ref={this.fallback} role="alert" className="panel-error">
        <p>This panel hit an error.</p>
        <button className="btn" onClick={this.reload}>
          <Icon name="refresh" />
          Reload panel
        </button>
      </div>
    );
  }
}
