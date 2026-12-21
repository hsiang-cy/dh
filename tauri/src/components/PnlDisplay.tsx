import { Badge } from '@astryxdesign/core/Badge';
import { HStack } from '@astryxdesign/core/HStack';
import { Text } from '@astryxdesign/core/Text';
import { formatCurrency, formatNumber, formatPct, getPnlTone } from '../lib/format';

interface PnlValueProps {
  value: number | null | undefined;
  mode?: 'currency' | 'pct' | 'number';
  decimals?: number;
  signed?: boolean;
  size?: 'xsm' | 'sm' | 'base' | 'lg' | 'xl' | '2xl';
  weight?: 'normal' | 'medium' | 'semibold' | 'bold';
}

export function PnlValue({
  value,
  mode = 'currency',
  decimals = 2,
  signed = true,
  size = 'base',
  weight = 'semibold',
}: PnlValueProps) {
  const tone = getPnlTone(value);
  const colorClass =
    tone === 'gain'
      ? 'text-red-vivid'
      : tone === 'loss'
        ? 'text-green-vivid'
        : 'text-secondary';

  let text = '—';
  if (mode === 'currency') {
    text = formatCurrency(value, signed);
  } else if (mode === 'pct') {
    text = formatPct(value, signed);
  } else {
    text = formatNumber(value, decimals, signed);
  }

  return (
    <HStack as="span" className={colorClass}>
      <Text color="inherit" size={size} weight={weight} hasTabularNumbers>
        {text}
      </Text>
    </HStack>
  );
}

interface PnlBadgeProps {
  value: number | null | undefined;
  mode?: 'currency' | 'pct' | 'number';
  decimals?: number;
  signed?: boolean;
}

export function PnlBadge({
  value,
  mode = 'pct',
  decimals = 2,
  signed = true,
}: PnlBadgeProps) {
  const tone = getPnlTone(value);
  const variant = tone === 'gain' ? 'red' : tone === 'loss' ? 'green' : 'neutral';

  let label = '—';
  if (mode === 'currency') {
    label = formatCurrency(value, signed);
  } else if (mode === 'pct') {
    label = formatPct(value, signed);
  } else {
    label = formatNumber(value, decimals, signed);
  }

  return <Badge variant={variant} label={label} />;
}
