import { Component, Fragment, type ReactNode } from "react";

type Props = Readonly<{ children: ReactNode }>;
type State = { failed: boolean; generation: number };

/** Keeps one panel's render error from blanking the app (R-16). Reload panel remounts the subtree. */
export class PanelBoundary extends Component<Props, State> {
  override state: State = { failed: false, generation: 0 };

  static getDerivedStateFromError(): Partial<State> {
    return { failed: true };
  }

  override render() {
    const { failed, generation } = this.state;
    if (!failed) return <Fragment key={generation}>{this.props.children}</Fragment>;
    return (
      <div role="alert" className="panel-error">
        <p>This panel hit an error.</p>
        <button className="btn" onClick={() => this.setState({ failed: false, generation: generation + 1 })}>
          Reload panel
        </button>
      </div>
    );
  }
}
