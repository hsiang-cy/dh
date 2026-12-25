import { useCallback, useEffect, useMemo, useState } from 'react';
import { Badge } from '@astryxdesign/core/Badge';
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
import { PnlValue } from '../components/PnlDisplay';
import type { DahowApiClient } from '../lib/api';
import { formatCurrency, formatNumber, formatPrice, formatShares } from '../lib/format';
import type { PositionItem, SymbolTradeItem, SymbolTradesResponse } from '../lib/types';

interface SymbolTradesTabProps {
  api: DahowApiClient;
  refreshNonce: number;
  initialCode: string;
  onCodeChange: (code: string) => void;
}

function holdingCost(row: PositionItem): number {
  const avgPrice = row.avg_price ?? row.price ?? 0;
  return row.total_cost ?? row.cost ?? avgPrice * row.quantity;
}

function holdingDividends(row: PositionItem): number {
  return row.total_ex_dividends ?? row.ex_dividends ?? 0;
}

function tradeKindLabel(row: SymbolTradeItem): string {
  if (row.kind === 'held_lot') return '持有中買進';
  if (row.kind === 'closed_buy') return '已平倉買進';
  if (row.side === 'sell') return '賣出';
  if (row.side === 'buy') return '買進';
  return row.kind || row.side;
}

export function SymbolTradesTab({
  api,
  refreshNonce,
  initialCode,
  onCodeChange,
}: SymbolTradesTabProps) {
  const [draft, setDraft] = useState<string>(initialCode);
  const [holdings, setHoldings] = useState<PositionItem[]>([]);
  const [payload, setPayload] = useState<SymbolTradesResponse | null>(null);
  const [loading, setLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setDraft(initialCode);
  }, [initialCode]);

  const loadHoldings = useCallback(async () => {
    try {
      const posRes = await api.getPositions();
      setHoldings(Array.isArray(posRes.positions) ? posRes.positions : []);
    } catch {
      setHoldings([]);
    }
  }, [api]);

  const loadTrades = useCallback(async () => {
    const code = initialCode.trim();
    if (!code) {
      setPayload(null);
      setError(null);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const res = await api.getSymbolTrades(code);
      setPayload(res);
    } catch (err) {
      setPayload(null);
      setError(err instanceof Error ? err.message : '無法載入個股交易紀錄');
    } finally {
      setLoading(false);
    }
  }, [api, initialCode]);

  useEffect(() => {
    void loadHoldings();
  }, [loadHoldings, refreshNonce]);

  useEffect(() => {
    void loadTrades();
  }, [loadTrades, refreshNonce]);

  const applyCode = () => {
    onCodeChange(draft.trim());
  };

  const holding = payload?.holding ?? null;
  const trades = payload?.trades ?? [];

  const tradeColumns = useMemo(
    () => [
      {
        key: 'date',
        header: '日期',
        renderCell: (row: SymbolTradeItem) => (
          <Text hasTabularNumbers>{row.date || '—'}</Text>
        ),
      },
      {
        key: 'kind',
        header: '類型',
        renderCell: (row: SymbolTradeItem) => (
          <Badge variant={row.side === 'sell' ? 'neutral' : 'info'} label={tradeKindLabel(row)} />
        ),
      },
      {
        key: 'quantity',
        header: '股數',
        align: 'end' as const,
        renderCell: (row: SymbolTradeItem) => (
          <Text hasTabularNumbers>{formatNumber(row.quantity)}</Text>
        ),
      },
      {
        key: 'price',
        header: '價格',
        align: 'end' as const,
        renderCell: (row: SymbolTradeItem) => (
          <Text hasTabularNumbers>{formatPrice(row.price)}</Text>
        ),
      },
      {
        key: 'amount',
        header: '金額',
        align: 'end' as const,
        renderCell: (row: SymbolTradeItem) => (
          <Text hasTabularNumbers>{formatCurrency(row.amount)}</Text>
        ),
      },
      {
        key: 'pnl',
        header: '損益',
        align: 'end' as const,
        renderCell: (row: SymbolTradeItem) =>
          row.pnl === null || row.pnl === undefined ? (
            <Text color="secondary">—</Text>
          ) : (
            <PnlValue value={row.pnl} />
          ),
      },
      {
        key: 'ex_dividends',
        header: '股利',
        align: 'end' as const,
        renderCell: (row: SymbolTradeItem) => (
          <Text hasTabularNumbers>{formatCurrency(row.ex_dividends ?? 0)}</Text>
        ),
      },
    ],
    [],
  );

  return (
    <VStack gap={5}>
      <HStack justify="between" align="end" wrap="wrap" gap={3}>
        <VStack gap={1}>
          <Heading level={2}>個股交易紀錄</Heading>
          <Text color="secondary" size="sm">
            查看單一標的目前持有中的買進、已平倉買進，以及全部賣出紀錄。
          </Text>
        </VStack>
        <HStack gap={2}>
          <TextInput
            label="股票代碼"
            isLabelHidden
            size="sm"
            placeholder="輸入代碼，例如 2330"
            value={draft}
            onChange={setDraft}
            hasClear
            width={180}
          />
          <Button
            label="查詢"
            size="sm"
            variant="primary"
            isLoading={loading}
            onClick={applyCode}
          />
        </HStack>
      </HStack>

      {holdings.length > 0 ? (
        <HStack gap={1.5} wrap="wrap">
          {holdings.map((row) => (
            <Button
              key={row.code}
              label={`${row.code} ${row.name || ''}`.trim()}
              size="sm"
              variant={initialCode === row.code ? 'primary' : 'secondary'}
              onClick={() => onCodeChange(row.code)}
            />
          ))}
        </HStack>
      ) : null}

      {error ? <Banner status="error" title="載入交易紀錄失敗" description={error} /> : null}

      {!initialCode.trim() ? (
        <EmptyState
          title="尚未選擇標的"
          description="從持股列表點選一檔，或在上方輸入股票代碼後查詢。"
        />
      ) : null}

      {initialCode.trim() && holding ? (
        <Grid columns={{ minWidth: 200, max: 4 }} gap={3}>
          <KpiCard
            label={`${holding.code} ${holding.name || payload?.name || ''}`.trim()}
            value={formatShares(holding.quantity)}
            subtext="目前持股"
          />
          <KpiCard label="取得成本" value={formatCurrency(holdingCost(holding))} />
          <KpiCard
            label="目前損益"
            value={<PnlValue value={holding.pnl} size="2xl" weight="bold" />}
          />
          <KpiCard label="已領股利" value={formatCurrency(holdingDividends(holding))} />
        </Grid>
      ) : null}

      {initialCode.trim() && !holding && payload ? (
        <Banner
          status="info"
          title={`${payload.code} ${payload.name || ''}`.trim()}
          description="此標的目前沒有持股，下方列出已同步的歷史買賣紀錄。"
        />
      ) : null}

      {loading ? (
        <HStack justify="center" padding={8}>
          <Spinner size="lg" label="正在載入交易紀錄…" />
        </HStack>
      ) : null}

      {initialCode.trim() && !loading ? (
        <Table
          data={trades}
          columns={tradeColumns}
          idKey={(row) =>
            `${row.date || ''}-${row.kind || row.side}-${row.dseq || ''}-${row.quantity}-${row.amount || 0}`
          }
          density="compact"
          hasHover
          isStriped
          emptyState={
            <EmptyState
              title="尚無交易紀錄"
              description="請先同步持股與已實現損益，並確認該代碼已有成交資料。"
              isCompact
            />
          }
        />
      ) : null}
    </VStack>
  );
}
