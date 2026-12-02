import { Component, ReactNode } from "react";
import { Banner, Button } from "../ui/kit";

/** Keeps one broken page from blanking the whole app. */
export class PageBoundary extends Component<{ children: ReactNode; resetKey: string }, { error: Error | null }> {
  state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  componentDidUpdate(prev: { resetKey: string }) {
    if (prev.resetKey !== this.props.resetKey && this.state.error) this.setState({ error: null });
  }
  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="page">
        <Banner tone="danger" title="This page could not be shown">
          Something went wrong on this screen. Your data is safe. Try again, and if it keeps happening tell Vahikosha Support: {this.state.error.message}
        </Banner>
        <div><Button onClick={() => this.setState({ error: null })}>Try again</Button></div>
      </div>
    );
  }
}
