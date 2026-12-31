import { KeyRound } from 'lucide-react';
import type { FormEvent } from 'react';

interface OperatorFormProps {
  kiosk?: boolean;
  token: string;
  onToken: (token: string) => void;
  error: string;
  pending: boolean;
  onSubmit: (event: FormEvent) => void;
  onCancel?: () => void;
}

export function OperatorForm({ kiosk, token, onToken, error, pending, onSubmit, onCancel }: OperatorFormProps) {
  const id = kiosk ? 'kiosk' : 'operator';
  return (
    <form onSubmit={onSubmit} className={kiosk ? 'dialog-card' : undefined}>
      <div className="dialog-body">
        <KeyRound aria-hidden="true" className="dialog-icon" />
        <div className="space-y-2">
          <h2 id={`${id}-auth-title`}>{kiosk ? 'Kiosk Operator Sign-In' : 'Operator Sign-In'}</h2>
          <p>{kiosk ? 'Enter your operator token to display the camera feed and live totals.' : 'Enter your operator token to unlock production controls.'}</p>
        </div>
        <div className="space-y-2">
          <label htmlFor={`${id}-token-input`} className="block text-sm font-semibold">Operator Token</label>
          <input id={`${id}-token-input`} type="password" autoComplete="current-password"
            className="console-input" placeholder="Paste operator token" value={token}
            aria-invalid={Boolean(error)} aria-describedby={error ? 'operator-error' : undefined}
            onChange={event => onToken(event.target.value)} />
          {error && <p id="operator-error" role="alert">{error}</p>}
        </div>
      </div>
      <div className="dialog-actions">
        {onCancel && <button type="button" className="control control-secondary" onClick={onCancel}>Cancel</button>}
        <button type="submit" disabled={pending || !token.trim()} className="control control-primary">
          {pending ? 'Verifying…' : kiosk ? 'Unlock Kiosk' : 'Unlock'}
        </button>
      </div>
    </form>
  );
}
