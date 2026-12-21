import type { ReactNode } from 'react';
import { Card } from '@astryxdesign/core/Card';
import { HStack } from '@astryxdesign/core/HStack';
import { Text } from '@astryxdesign/core/Text';
import { VStack } from '@astryxdesign/core/VStack';

interface KpiCardProps {
  label: string;
  value: ReactNode;
  subtext?: ReactNode;
  badge?: ReactNode;
  variant?: 'default' | 'muted' | 'red' | 'green' | 'blue' | 'orange';
}

export function KpiCard({
  label,
  value,
  subtext,
  badge,
  variant = 'default',
}: KpiCardProps) {
  return (
    <Card padding={4} variant={variant}>
      <VStack gap={1.5}>
        <HStack justify="between" align="center" gap={2}>
          <Text type="label" color="secondary" size="sm">
            {label}
          </Text>
          {badge}
        </HStack>
        <VStack gap={0.5}>
          {typeof value === 'string' || typeof value === 'number' ? (
            <Text size="2xl" weight="bold" hasTabularNumbers>
              {value}
            </Text>
          ) : (
            value
          )}
        </VStack>
        {subtext ? (
          typeof subtext === 'string' ? (
            <Text type="supporting" color="secondary" size="xsm" hasTabularNumbers>
              {subtext}
            </Text>
          ) : (
            subtext
          )
        ) : null}
      </VStack>
    </Card>
  );
}
