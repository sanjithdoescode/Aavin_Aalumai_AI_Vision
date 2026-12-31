import type { ReactNode } from 'react';
import { AlertOctagon, AlertTriangle, CircleCheck, CircleDashed, Inbox } from 'lucide-react';
import { milkVariantColors } from '@/lib/variants';
import type { CrateRecord } from '@/types';

const verdictIcons = { pass: CircleCheck, warn: AlertTriangle, defect: AlertOctagon };

export function Verdict({ crate }: { crate: CrateRecord }) {
  const level = crate.verdict_level;
  const Icon = level === 'pass' || level === 'warn' || level === 'defect' ? verdictIcons[level] : CircleDashed;
  return (
    <span className="verdict" data-level={level}>
      <Icon aria-hidden="true" size={15} />{crate.verdict}
    </span>
  );
}

export function VariantMark({ sku }: { sku: string }) {
  return (
    <svg className={`variant-mark ${milkVariantColors(sku).ring}`} viewBox="0 0 32 40" fill="none"
      strokeWidth="1.6" strokeLinejoin="round" strokeLinecap="round" aria-hidden="true">
      <path d="M4 3h24l-1 5q4 12 0 24l1 5H4l1-5Q1 20 5 8Z" fill="white" />
      <path d="M5 7h22M5 33h22" />
      <path d="M5 28c9 3 14-5 22-2" strokeWidth="3.5" />
      <path d="M16 11c-1 2-4 5-4 7a4 4 0 0 0 8 0c0-2-3-5-4-7Z" />
    </svg>
  );
}

export function EmptyState({ busy, error, children }: { busy?: boolean; error?: boolean; children: ReactNode }) {
  const Icon = error ? AlertTriangle : Inbox;
  return (
    <div role="status" className={`empty-state${error ? ' failed' : ''}`}>
      {busy && !error ? <span aria-hidden="true" className="loading-lines" /> : <Icon aria-hidden="true" size={22} />}
      <span>{children}</span>
    </div>
  );
}

export function Meter({ percent, tone }: { percent?: number; tone?: 'pass' | 'warn' | 'defect' }) {
  const width = percent != null && Number.isFinite(percent) ? Math.max(0, Math.min(percent, 100)) : 0;
  return <span aria-hidden="true" className="meter" data-level={tone}><span style={{ width: `${width}%` }} /></span>;
}
