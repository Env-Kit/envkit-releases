import { useCallback, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import { isAiAgentError } from '@shared/ai-agent';
import { Icon } from '@/components/Icon';
import { Markdown } from '@/components/Markdown';
import { Modal } from '@/components/ui/Modal';
import { Button, Spinner } from '@/components/ui/primitives';
import { prettifyError } from '@/lib/pretty-error';
import { useToast } from '@/lib/toast';
import { copyText } from '@/lib/clipboard';

/** The AI page's route (components/shell/nav.ts). */
export const AI_PAGE_ROUTE = '/ai';

type AnswerState =
  | { status: 'idle' }
  | { status: 'asking' }
  | { status: 'done'; agent: string; text: string }
  | { status: 'failed'; message: string };

/**
 * One "Explain with AI" question at a time: `ask` opens the dialog and runs the
 * request; a newer ask replaces an older one still in flight.
 */
export function useAiAnswer() {
  const [state, setState] = useState<AnswerState>({ status: 'idle' });
  const seq = useRef(0);
  const ask = useCallback(async (run: () => Promise<{ agent: string; text: string }>) => {
    const id = ++seq.current;
    setState({ status: 'asking' });
    try {
      const res = await run();
      if (id === seq.current) setState({ status: 'done', agent: res.agent, text: res.text });
    } catch (err) {
      if (id === seq.current) setState({ status: 'failed', message: prettifyError(err) });
    }
  }, []);
  const close = useCallback(() => {
    seq.current++;
    setState({ status: 'idle' });
  }, []);
  return { state, ask, close, busy: state.status === 'asking' };
}

/**
 * Error toast for an AI feature: an agent problem (none installed, not logged
 * in) is the user's to fix, so it carries a link to the AI page and no "team
 * notified" line (environment-errors.ts drops that from the text alone).
 */
export function useAiErrorToast() {
  const { t } = useTranslation();
  const toast = useToast();
  const navigate = useNavigate();
  return useCallback(
    (err: unknown) => {
      const message = prettifyError(err);
      toast.error(
        message,
        isAiAgentError(message) ? { action: { label: t('aiAgent.openAiPage'), onClick: () => navigate(AI_PAGE_ROUTE) } } : undefined,
      );
    },
    [navigate, t, toast],
  );
}

/** The answer. Agents write Markdown; `Markdown` builds elements, never raw HTML. */
export function AiAnswerModal({ state, onClose }: { state: AnswerState; onClose: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const navigate = useNavigate();
  const open = state.status !== 'idle';
  const title = state.status === 'done' ? t('aiAgent.answerTitle', { agent: state.agent }) : t('aiAgent.explain');

  const copy = async (text: string) => {
    if (await copyText(text)) toast.success(t('aiAgent.copied'));
    else toast.error(t('settings.mcp.copyFailed'), { reported: false });
  };

  return (
    <Modal open={open} onClose={onClose} title={title} className="max-w-xl">
      <div className="flex flex-col gap-4">
        {state.status === 'asking' && (
          <p className="flex items-center gap-2 text-sm text-text-secondary" role="status">
            <Spinner />
            {t('aiAgent.asking')}
          </p>
        )}
        {state.status === 'failed' && (
          <div className="flex flex-col gap-3">
            <p role="alert" className="text-sm break-words whitespace-pre-line text-danger [overflow-wrap:anywhere]">
              {state.message}
            </p>
            {isAiAgentError(state.message) && (
              <Button
                size="sm"
                variant="primary"
                className="self-start"
                onClick={() => {
                  onClose();
                  navigate(AI_PAGE_ROUTE);
                }}
              >
                <Icon name="sparkles" size={14} />
                {t('aiAgent.openAiPage')}
              </Button>
            )}
          </div>
        )}
        {state.status === 'done' && (
          <>
            <div className="rounded-lg bg-surface/40 px-4 py-3 text-sm text-foreground ring-1 ring-inset ring-border select-text">
              <Markdown text={state.text} className="ssh-md-compact" />
            </div>
            <div className="flex items-center justify-between gap-3">
              <p className="text-xs text-text-muted">{t('aiAgent.answerNote')}</p>
              <Button size="sm" variant="ghost" className="shrink-0" onClick={() => void copy(state.text)}>
                <Icon name="copy" size={13} />
                {t('common.copy')}
              </Button>
            </div>
          </>
        )}
      </div>
    </Modal>
  );
}
