import { useCallback, useEffect, useMemo, useState } from 'react';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { EmptyState } from '@astryxdesign/core/EmptyState';
import { Grid } from '@astryxdesign/core/Grid';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { Spinner } from '@astryxdesign/core/Spinner';
import { Table } from '@astryxdesign/core/Table';
import { Text } from '@astryxdesign/core/Text';
import { TextInput } from '@astryxdesign/core/TextInput';
import { VStack } from '@astryxdesign/core/VStack';
import { KpiCard } from '../components/KpiCard';
import { PnlBadge, PnlValue } from '../components/PnlDisplay';
import type { DahowApiClient } from '../lib/api';
import { formatCurrency, formatShares } from '../lib/format';
import type { PositionItem } from '../lib/types';

interface PositionsTabProps {
  api: DahowApiClient;
  refreshNonce: number;
  onSelectSymbol: (code: string) => void;
}

function holdingCost(row: PositionItem): number {
  const avgPrice = row.avg_price ?? row.price ?? 0;
  return row.total_cost ?? row.cost ?? avgPrice * row.quantity;
}

function holdingDividends(row: PositionItem): number {
  return row.total_ex_dividends ?? row.ex_dividends ?? 0;
}

export function PositionsTab({ api, refreshNonce, onSelectSymbol }: PositionsTabProps) {
  const [keyword, setKeyword] = useState<string>('');
  const [positions, setPositions] = useState<PositionItem[]>([]);
  const [loading, setLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);

  const loadData = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const posRes = await api.getPositions(keyword.trim() || undefined);
      setPositions(Array.isArray(posRes.positions) ? posRes.positions : []);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入持股資料');
    } finally {
      setLoading(false);
    }
  }, [api, keyword]);

  useEffect(() => {
    void loadData();
  }, [loadData, refreshNonce]);

  const totals = useMemo(() => {
    let cost = 0;
    let unrealized = 0;
    let exDiv = 0;
    for (const p of positions) {
      cost += holdingCost(p);
      unrealized += p.pnl ?? 0;
      exDiv += holdingDividends(p);
    }
    const returnPct = cost > 0 ? (unrealized / cost) * 100 : 0;
    return { cost, unrealized, exDiv, returnPct };
  }, [positions]);

  const posColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (row: PositionItem) => (
          <Button
            label={`${row.code} ${row.name || ''}`.trim()}
            size="sm"
            variant="ghost"
            onClick={() => onSelectSymbol(row.code)}
          />
        ),
      },
      {
        key: 'quantity',
        header: '股數',
        align: 'end' as const,
        renderCell: (row: PositionItem) => (
          <Text hasTabularNumbers>{formatShares(row.quantity)}</Text>
        ),
      },
      {
        key: 'cost',
        header: '取得成本',
        align: 'end' as const,
        renderCell: (row: PositionItem) => (
          <Text hasTabularNumbers>{formatCurrency(holdingCost(row))}</Text>
        ),
      },
      {
        key: 'pnl',
        header: '目前損益',
        align: 'end' as const,
        renderCell: (row: PositionItem) => <PnlValue value={row.pnl} />,
      },
      {
        key: 'total_ex_dividends',
        header: '已領股利',
        align: 'end' as const,
        renderCell: (row: PositionItem) => (
          <Text hasTabularNumbers>{formatCurrency(holdingDividends(row))}</Text>
        ),
      },
    ],
    [onSelectSymbol],
  );

  return (
    <VStack gap={5}>
      <HStack justify="between" align="end" wrap="wrap" gap={3}>
        <VStack gap={1}>
          <Heading level={2}>現有持股</Heading>
          <Text color="secondary" size="sm">
            顯示取得成本、目前損益與已領股利。點選標的可查看該檔全部交易紀錄。
          </Text>
        </VStack>
        <HStack gap={2}>
          <TextInput
            label="篩選持股"
            isLabelHidden
            size="sm"
            placeholder="篩選代碼或名稱…"
            value={keyword}
            onChange={setKeyword}
            hasClear
            width={180}
          />
          <Button
            label="重新整理"
            size="sm"
            variant="primary"
            isLoading={loading}
            onClick={() => void loadData()}
          />
        </HStack>
      </HStack>

      {error ? <Banner status="error" title="載入持股失敗" description={error} /> : null}

      <Grid columns={{ minWidth: 200, max: 4 }} gap={3}>
        <KpiCard label="持股總成本" value={formatCurrency(totals.cost)} subtext={`${positions.length} 檔標的`} />
        <KpiCard
          label="目前損益"
          value={<PnlValue value={totals.unrealized} size="2xl" weight="bold" />}
          badge={<PnlBadge value={totals.returnPct} mode="pct" />}
        />
        <KpiCard
          label="已領股利"
          value={formatCurrency(totals.exDiv)}
          subtext="計入分批買進除息調整"
        />
      </Grid>

      {loading && positions.length === 0 ? (
        <HStack justify="center" padding={8}>
          <Spinner size="lg" label="正在載入持股資料…" />
        </HStack>
      ) : (
        <Table
          data={positions}
          columns={posColumns}
          idKey="code"
          density="compact"
          hasHover
          isStriped
          emptyState={
            <EmptyState
              title="目前無持股紀錄"
              description="請透過右上角同步控制面板更新最新現股庫存。"
              isCompact
            />
          }
        />
      )}
    </VStack>
  );
}
