import { count } from '@/lib/format';

/** Each division represents one expected pouch. The number also shows overfill. */
export function PouchGauge({ actual, expected }: { actual?: number; expected?: number }) {
  const target = expected && expected > 0 ? expected : 0;
  const filled = Math.max(0, Math.min(actual ?? 0, target));
  return (
    <div className="pouch-gauge">
      <svg aria-hidden="true" viewBox="0 0 120 120" fill="none" strokeWidth="8">
        <circle cx="60" cy="60" r="54" stroke="#e5ebf2" />
        {target > 0 && <>
          <circle cx="60" cy="60" r="54" transform="rotate(-90 60 60)" stroke="currentColor"
            pathLength={target} strokeDasharray={`${filled} ${target}`} />
          <circle cx="60" cy="60" r="54" transform="rotate(-90 60 60)" stroke="white"
            strokeWidth="10" pathLength={target} strokeDasharray="0.12 0.88" strokeDashoffset="0.06" />
        </>}
      </svg>
      <dl>
        <dt>Verified pouches</dt>
        <dd>{count(actual)}{target > 0 && <span> / {count(target)}</span>}</dd>
      </dl>
    </div>
  );
}
