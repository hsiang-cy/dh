export type PnlTone = 'gain' | 'loss' | 'flat';

export type IsoDate = `${number}${number}${number}${number}-${number}${number}-${number}${number}`;

export function toIsoDate(value: string | undefined | null): IsoDate | undefined {
  if (!value || !/^\d{4}-\d{2}-\d{2}$/.test(value)) {
    return undefined;
  }
  return value as IsoDate;
}

export function getPnlTone(value: number | null | undefined): PnlTone {
  if (value === null || value === undefined || Number.isNaN(value) || value === 0) {
    return 'flat';
  }
  return value > 0 ? 'gain' : 'loss';
}

export function formatCurrency(value: number | null | undefined, signed = false): string {
  if (value === null || value === undefined || Number.isNaN(value)) {
    return '—';
  }
  const rounded = Math.round(value);
  const formatted = Math.abs(rounded).toLocaleString('zh-TW');
  if (rounded < 0) {
    return `-$${formatted}`;
  }
  if (signed && rounded > 0) {
    return `+$${formatted}`;
  }
  return `$${formatted}`;
}

export function formatNumber(
  value: number | null | undefined,
  decimals = 0,
  signed = false,
): string {
  if (value === null || value === undefined || Number.isNaN(value)) {
    return '—';
  }
  const abs = Math.abs(value).toLocaleString('zh-TW', {
    minimumFractionDigits: decimals,
    maximumFractionDigits: decimals,
  });
  if (value < 0) {
    return `-${abs}`;
  }
  if (signed && value > 0) {
    return `+${abs}`;
  }
  return abs;
}

export function formatPrice(value: number | null | undefined): string {
  if (value === null || value === undefined || Number.isNaN(value)) {
    return '—';
  }
  return value.toLocaleString('zh-TW', {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  });
}

export function formatPct(value: number | null | undefined, signed = true): string {
  if (value === null || value === undefined || Number.isNaN(value)) {
    return '—';
  }
  const abs = Math.abs(value).toFixed(2);
  if (value < 0) {
    return `-${abs}%`;
  }
  if (signed && value > 0) {
    return `+${abs}%`;
  }
  return `${abs}%`;
}

export function formatShares(shares: number | null | undefined): string {
  if (shares === null || shares === undefined || Number.isNaN(shares)) {
    return '—';
  }
  const lots = shares / 1000;
  if (shares >= 1000 && shares % 1000 === 0) {
    return `${shares.toLocaleString('zh-TW')} 股 (${lots} 張)`;
  }
  return `${shares.toLocaleString('zh-TW')} 股`;
}

export function formatTimestamp(ts: number | string | null | undefined): string {
  if (ts === null || ts === undefined || ts === '') {
    return '—';
  }
  if (typeof ts === 'string') {
    return ts.replace('T', ' ').slice(0, 19);
  }
  const ms = ts > 1e15 ? Math.floor(ts / 1e6) : ts > 1e12 ? ts : ts * 1000;
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) {
    return String(ts);
  }
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

export function formatIsoDateOffset(daysOffset: number): string {
  const d = new Date();
  d.setDate(d.getDate() + daysOffset);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

export function formatYearStart(): string {
  const d = new Date();
  return `${d.getFullYear()}-01-01`;
}

function escapeCsvCell(value: unknown): string {
  if (value === null || value === undefined) {
    return '';
  }
  const str = String(value);
  if (str.includes(',') || str.includes('"') || str.includes('\n') || str.includes('\r')) {
    return `"${str.replace(/"/g, '""')}"`;
  }
  return str;
}

export function buildCsvContent(
  headers: string[],
  rows: Array<Array<unknown>>,
): string {
  const lines = [
    headers.map(escapeCsvCell).join(','),
    ...rows.map((row) => row.map(escapeCsvCell).join(',')),
  ];
  return `\uFEFF${lines.join('\r\n')}`;
}
