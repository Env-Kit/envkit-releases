import { Button, Callout } from '@/components/ui/primitives';
import { Component, type ErrorInfo, type ReactNode } from 'react';
import i18n from 'i18next';
import { reloadWindow, reportError } from '@/lib/error-reporting';

interface Props {
  children: ReactNode;
}

interface State {
  error: Error | null;
}

/**
 * Catches render/lifecycle errors anywhere in the React tree so a single broken
 * component shows a recoverable fallback instead of a blank white window — and
 * logs the crash (with its component stack) to the app.log error file.
 */
export class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    reportError({
      source: 'react',
      message: error.message,
      stack: error.stack,
      componentStack: info.componentStack ?? undefined,
    });
  }

  private handleReload = (): void => {
    reloadWindow();
  };

  private handleOpenLog = (): void => {
    void window.envkit?.diagnostics?.openLog?.();
  };

  render(): ReactNode {
    const { error } = this.state;
    if (!error) return this.props.children;
    const t = i18n.t.bind(i18n);

    return (
      <div className="flex h-screen w-screen flex-col items-center justify-center gap-4 bg-background p-8 text-center">
        <div className="max-w-lg space-y-3">
          <h1 className="text-xl font-semibold text-danger">{t('ux.errorBoundary.title')}</h1>
          <p className="text-sm text-text-secondary">{t('ux.errorBoundary.body')}</p>
          <details className="text-start">
            <summary className="cursor-pointer rounded-sm text-xs text-text-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60">
              {t('ux.errorBoundary.details')}
            </summary>
            <Callout tone="danger" icon={false} className="mt-2 p-0">
              <pre className="max-h-40 overflow-auto p-3 text-start font-mono text-xs text-foreground">{error.message}</pre>
            </Callout>
          </details>
          <div className="flex justify-center gap-3 pt-1">
            <Button variant="primary" onClick={this.handleReload}>
              {t('ux.errorBoundary.reload')}
            </Button>
            <Button onClick={this.handleOpenLog}>{t('ux.errorBoundary.openLog')}</Button>
          </div>
        </div>
      </div>
    );
  }
}
