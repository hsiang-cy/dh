import { useCallback, useEffect, useMemo, useState } from 'react';
import { Badge } from '@astryxdesign/core/Badge';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { Card } from '@astryxdesign/core/Card';
import { Divider } from '@astryxdesign/core/Divider';
import { EmptyState } from '@astryxdesign/core/EmptyState';
import { Grid } from '@astryxdesign/core/Grid';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { ProgressBar } from '@astryxdesign/core/ProgressBar';
import { Spinner } from '@astryxdesign/core/Spinner';
import { Table } from '@astryxdesign/core/Table';
import { Tab, TabList } from '@astryxdesign/core/TabList';
import { Text } from '@astryxdesign/core/Text';
import { TextInput } from '@astryxdesign/core/TextInput';
import { VStack } from '@astryxdesign/core/VStack';
import { KpiCard } from '../components/KpiCard';
import { PnlBadge, PnlValue } from '../components/PnlDisplay';
import type { DahowApiClient } from '../lib/api';
import {
  buildCsvContent,
  formatCurrency,
  formatNumber,
  formatPrice,
  formatShares,
} from '../lib/format';
import { saveCsvFile } from '../lib/platform';
import type {
  DcaVsLotItem,
  PositionItem,
  PositionLot,
  SettlementItem,
  TradingLimitsResponse,
} from '../lib/types';

interface PositionsTabProps {
  api: DahowApiClient;
  refreshNonce: number;
  onSelectSymbol: (code: string, region?: string) => void;
}

export function PositionsTab({ api, refreshNonce, onSelectSymbol }: PositionsTabProps) {
  const [subTab, setSubTab] = useState<string>('inventory');
  const [keyword, setKeyword] = useState<string>('');

  const [positions, setPositions] = useState<PositionItem[]>([]);
  const [settlements, setSettlements] = useState<SettlementItem[]>([]);
  const [accBalance, setAccBalance] = useState<number | null>(null);
  const [limits, setLimits] = useState<TradingLimitsResponse | null>(null);
  const [dcaRows, setDcaRows] = useState<DcaVsLotItem[]>([]);
  const [expandedCode, setExpandedCode] = useState<string | null>(null);

  const [loading, setLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [exportMsg, setExportMsg] = useState<string | null>(null);

  const loadData = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [posRes, setRes, balRes, limRes, dcaRes] = await Promise.all([
        api.getPositions(keyword.trim() || undefined),
        api.getSettlements().catch(() => [] as SettlementItem[]),
        api.getAccountBalance().catch(() => null),
        api.getTradingLimits().catch(() => null),
        api.getPositionsDcaVsLot().catch(() => [] as DcaVsLotItem[]),
      ]);
      setPositions(Array.isArray(posRes.positions) ? posRes.positions : []);
      setSettlements(
        Array.isArray(posRes.settlements) && posRes.settlements.length > 0
          ? posRes.settlements
          : Array.isArray(setRes)
            ? setRes
            : [],
      );
      setAccBalance(posRes.acc_balance ?? balRes?.acc_balance ?? null);
      setLimits(limRes);
      setDcaRows(Array.isArray(dcaRes) ? dcaRes : []);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入持股與交割資料');
    } finally {
      setLoading(false);
    }
  }, [api, keyword]);

  useEffect(() => {
    void loadData();
  }, [loadData, refreshNonce]);

  const totals = useMemo(() => {
    let cost = 0;
    let marketValue = 0;
    let unrealized = 0;
    let exDiv = 0;
    for (const p of positions) {
      const avgPrice = p.avg_price ?? p.price ?? 0;
      const c = p.total_cost ?? p.cost ?? avgPrice * p.quantity;
      const mv = p.market_value ?? p.last_price * p.quantity;
      cost += c;
      marketValue += mv;
      unrealized += p.pnl ?? mv - c;
      exDiv += p.total_ex_dividends ?? p.ex_dividends ?? 0;
    }
    const returnPct = cost > 0 ? ((unrealized + exDiv) / cost) * 100 : 0;
    return { cost, marketValue, unrealized, exDiv, returnPct };
  }, [positions]);

  const expandedPosition = useMemo(
    () => positions.find((p) => p.code === expandedCode) || null,
    [positions, expandedCode],
  );

  const handleExportCsv = async () => {
    const csv = buildCsvContent(
      ['代碼', '名稱', '股數', '均價', '現價', '總成本', '現值', '未實現損益', '累計除息', '含息報酬率%'],
      positions.map((p) => {
        const avgPrice = p.avg_price ?? p.price ?? 0;
        const c = p.total_cost ?? p.cost ?? avgPrice * p.quantity;
        const mv = p.market_value ?? p.last_price * p.quantity;
        const div = p.total_ex_dividends ?? p.ex_dividends ?? 0;
        const pct =
          p.return_with_div_pct ??
          p.return_pct ??
          (c > 0 ? (((p.pnl ?? mv - c) + div) / c) * 100 : 0);
        return [
          p.code,
          p.name || '',
          p.quantity,
          avgPrice,
          p.last_price,
          Math.round(c),
          Math.round(mv),
          Math.round(p.pnl ?? mv - c),
          Math.round(div),
          pct.toFixed(2),
        ];
      }),
    );
    const msg = await saveCsvFile(`dahow_positions_${new Date().toISOString().slice(0, 10)}.csv`, csv);
    setExportMsg(msg);
  };

  const posColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (row: PositionItem) => (
          <HStack gap={1.5} align="center" wrap="wrap">
            <Button
              label={`${row.code} ${row.name || ''}`.trim()}
              size="sm"
              variant="ghost"
              onClick={() => onSelectSymbol(row.code, 'TW')}
            />
            {row.is_punish ? <Badge variant="error" label="處置" /> : null}
            {row.is_notice ? <Badge variant="warning" label="注意" /> : null}
          </HStack>
        ),
      },
      {
        key: 'quantity',
        header: '精確股數',
        align: 'end' as const,
        renderCell: (row: PositionItem) => (
          <Text hasTabularNumbers>{formatShares(row.quantity)}</Text>
        ),
      },
      {
        key: 'avg_price',
        header: '均價',
        align: 'end' as const,
        renderCell: (row: PositionItem) => (
          <Text hasTabularNumbers>{formatPrice(row.avg_price ?? row.price)}</Text>
        ),
      },
      {
        key: 'last_price',
        header: '現價',
        align: 'end' as const,
        renderCell: (row: PositionItem) => (
          <Text weight="semibold" hasTabularNumbers>
            {formatPrice(row.last_price)}
          </Text>
        ),
      },
      {
        key: 'total_cost',
        header: '成本',
        align: 'end' as const,
        renderCell: (row: PositionItem) => {
          const avgPrice = row.avg_price ?? row.price ?? 0;
          return (
            <Text hasTabularNumbers>
              {formatCurrency(row.total_cost ?? row.cost ?? avgPrice * row.quantity)}
            </Text>
          );
        },
      },
      {
        key: 'market_value',
        header: '市值',
        align: 'end' as const,
        renderCell: (row: PositionItem) => (
          <Text hasTabularNumbers>
            {formatCurrency(row.market_value ?? row.last_price * row.quantity)}
          </Text>
        ),
      },
      {
        key: 'pnl',
        header: '未實現損益',
        align: 'end' as const,
        renderCell: (row: PositionItem) => <PnlValue value={row.pnl} />,
      },
      {
        key: 'total_ex_dividends',
        header: '累計除權息',
        align: 'end' as const,
        renderCell: (row: PositionItem) => (
          <Text hasTabularNumbers>{formatCurrency(row.total_ex_dividends ?? row.ex_dividends ?? 0)}</Text>
        ),
      },
      {
        key: 'return_with_div_pct',
        header: '含息報酬率',
        align: 'end' as const,
        renderCell: (row: PositionItem) => {
          const avgPrice = row.avg_price ?? row.price ?? 0;
          const c = row.total_cost ?? row.cost ?? avgPrice * row.quantity;
          const div = row.total_ex_dividends ?? row.ex_dividends ?? 0;
          const pct =
            row.return_with_div_pct ??
            row.return_pct ??
            (c > 0 ? ((row.pnl + div) / c) * 100 : 0);
          return <PnlBadge value={pct} mode="pct" />;
        },
      },
      {
        key: 'lots',
        header: '分批買進',
        align: 'end' as const,
        renderCell: (row: PositionItem) => (
          <Button
            label={
              expandedCode === row.code
                ? '收合分批'
                : `展開 (${row.lots?.length ?? 0} 筆)`
            }
            size="sm"
            variant={expandedCode === row.code ? 'primary' : 'secondary'}
            onClick={() =>
              setExpandedCode((curr) => (curr === row.code ? null : row.code))
            }
          />
        ),
      },
    ],
    [expandedCode, onSelectSymbol],
  );

  const lotColumns = useMemo(
    () => [
      {
        key: 'buy_date',
        header: '買進日期',
        renderCell: (lot: PositionLot) => (
          <Text hasTabularNumbers>{lot.buy_date || lot.date || '—'}</Text>
        ),
      },
      {
        key: 'quantity',
        header: '股數',
        align: 'end' as const,
        renderCell: (lot: PositionLot) => (
          <Text hasTabularNumbers>{formatNumber(lot.quantity)}</Text>
        ),
      },
      {
        key: 'unit_price',
        header: '估算單價',
        align: 'end' as const,
        renderCell: (lot: PositionLot) => {
          const unitPrice = lot.quantity > 0 ? lot.cost / lot.quantity : lot.price;
          return <Text hasTabularNumbers>{formatPrice(unitPrice)}</Text>;
        },
      },
      {
        key: 'cost',
        header: '買進總成本',
        align: 'end' as const,
        renderCell: (lot: PositionLot) => (
          <Text hasTabularNumbers>{formatCurrency(lot.cost)}</Text>
        ),
      },
      {
        key: 'market_value',
        header: '目前市值',
        align: 'end' as const,
        renderCell: (lot: PositionLot) => (
          <Text hasTabularNumbers>{formatCurrency(lot.market_value ?? lot.last_price)}</Text>
        ),
      },
      {
        key: 'pnl',
        header: '未實現損益',
        align: 'end' as const,
        renderCell: (lot: PositionLot) => <PnlValue value={lot.pnl} />,
      },
      {
        key: 'ex_dividends',
        header: '除權息調整',
        align: 'end' as const,
        renderCell: (lot: PositionLot) => (
          <Text hasTabularNumbers>{formatCurrency(lot.ex_dividends)}</Text>
        ),
      },
      {
        key: 'fee',
        header: '手續費／息',
        align: 'end' as const,
        renderCell: (lot: PositionLot) => (
          <Text color="secondary" hasTabularNumbers>
            {formatCurrency((lot.fee || 0) + (lot.interest || 0))}
          </Text>
        ),
      },
    ],
    [],
  );

  const dcaColumns = useMemo(
    () => [
      { key: 'code', header: '代碼' },
      { key: 'name', header: '名稱' },
      {
        key: 'lot_type_label',
        header: '買入類型',
        renderCell: (r: DcaVsLotItem) => (
          <Badge variant="info" label={r.lot_type_label || r.buy_type || r.lot_type || '—'} />
        ),
      },
      {
        key: 'buy_count',
        header: '買入次數',
        align: 'end' as const,
        renderCell: (r: DcaVsLotItem) => <Text hasTabularNumbers>{formatNumber(r.buy_count)}</Text>,
      },
      {
        key: 'total_shares',
        header: '總股數',
        align: 'end' as const,
        renderCell: (r: DcaVsLotItem) => <Text hasTabularNumbers>{formatNumber(r.total_shares)}</Text>,
      },
      {
        key: 'avg_cost',
        header: '平均成本',
        align: 'end' as const,
        renderCell: (r: DcaVsLotItem) => <Text hasTabularNumbers>{formatPrice(r.avg_cost)}</Text>,
      },
      {
        key: 'total_return_with_div',
        header: '含息損益',
        align: 'end' as const,
        renderCell: (r: DcaVsLotItem) => (
          <PnlValue value={r.total_return_with_div ?? r.total_pnl_with_div} />
        ),
      },
      {
        key: 'return_with_div_pct',
        header: '含息報酬率',
        align: 'end' as const,
        renderCell: (r: DcaVsLotItem) => <PnlBadge value={r.return_with_div_pct} mode="pct" />,
      },
    ],
    [],
  );

  return (
    <VStack gap={5}>
      <HStack justify="between" align="end" wrap="wrap" gap={3}>
        <VStack gap={1}>
          <Heading level={2}>現股庫存、交割款與交易額度</Heading>
          <Text color="secondary" size="sm">
            精確至股數（含零股與定期定額）、逐筆買進成本與除權息調整、T+0/T+1/T+2 交割款及盤中額度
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
            label="匯出 CSV"
            size="sm"
            variant="secondary"
            isDisabled={positions.length === 0}
            onClick={() => void handleExportCsv()}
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
      {exportMsg ? (
        <Banner
          status="success"
          title="匯出成功"
          description={exportMsg}
          isDismissable
          onDismiss={() => setExportMsg(null)}
        />
      ) : null}

      <Grid columns={{ minWidth: 200, max: 5 }} gap={3}>
        <KpiCard label="持股總成本" value={formatCurrency(totals.cost)} subtext={`${positions.length} 檔標的`} />
        <KpiCard label="持股總市值" value={formatCurrency(totals.marketValue)} />
        <KpiCard
          label="未實現損益"
          value={<PnlValue value={totals.unrealized} size="2xl" weight="bold" />}
          badge={<PnlBadge value={totals.returnPct} mode="pct" />}
        />
        <KpiCard
          label="累計除權息"
          value={formatCurrency(totals.exDiv)}
          subtext="計入分批買進除息調整"
        />
        <KpiCard
          label="銀行交割餘額"
          value={formatCurrency(accBalance)}
          subtext="最新快取帳戶餘額"
        />
      </Grid>

      <TabList value={subTab} onChange={setSubTab} hasDivider>
        <Tab value="inventory" label={`現股庫存 (${positions.length})`} />
        <Tab value="dca" label="零股／定期定額 vs 整張" />
        <Tab value="settlements" label="交割款與盤中額度" />
      </TabList>

      {loading && positions.length === 0 ? (
        <HStack justify="center" padding={8}>
          <Spinner size="lg" label="正在載入庫存資料…" />
        </HStack>
      ) : null}

      {subTab === 'inventory' ? (
        <VStack gap={4}>
          {expandedPosition ? (
            <Card padding={4} variant="muted">
              <VStack gap={3}>
                <HStack justify="between" align="center" wrap="wrap" gap={2}>
                  <HStack gap={2} align="center">
                    <Heading level={4}>
                      分批買進明細與除權息：{expandedPosition.code} {expandedPosition.name || ''}
                    </Heading>
                    <Badge variant="info" label={formatShares(expandedPosition.quantity)} />
                  </HStack>
                  <Button
                    label="收合明細"
                    size="sm"
                    variant="ghost"
                    onClick={() => setExpandedCode(null)}
                  />
                </HStack>
                <Divider />
                <Table
                  data={expandedPosition.lots || []}
                  columns={lotColumns}
                  idKey={(l) => `${l.buy_date || l.date}-${l.dseq || l.quantity}-${l.cost}`}
                  density="compact"
                  emptyState={
                    <EmptyState
                      title="尚無分批明細"
                      description="請同步「持股與分批買進明細」以載入每筆買入成本與除權息。"
                      isCompact
                    />
                  }
                />
              </VStack>
            </Card>
          ) : null}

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
        </VStack>
      ) : null}

      {subTab === 'dca' ? (
        <Table
          data={dcaRows}
          columns={dcaColumns}
          idKey={(r) => `${r.code}-${r.lot_type || r.lot_type_label || r.buy_type || ''}`}
          density="compact"
          hasHover
          isStriped
          emptyState={
            <EmptyState
              title="無零股與整張比較資料"
              description="需要已同步的 position_details 分批買進明細。"
              isCompact
            />
          }
        />
      ) : null}

      {subTab === 'settlements' ? (
        <Grid columns={{ minWidth: 360, max: 2 }} gap={4}>
          <Card padding={4}>
            <VStack gap={3}>
              <Heading level={4}>T+0 / T+1 / T+2 交割款明細</Heading>
              {settlements.length > 0 ? (
                <VStack gap={2}>
                  {settlements.map((s) => (
                    <Card key={`${s.t_day}-${s.date}`} padding={3} variant="muted">
                      <HStack justify="between" align="center">
                        <HStack gap={2} align="center">
                          <Badge variant="info" label={`T+${s.t_day}`} />
                          <Text hasTabularNumbers>{s.date}</Text>
                        </HStack>
                        <PnlValue value={s.amount} size="lg" weight="bold" />
                      </HStack>
                    </Card>
                  ))}
                </VStack>
              ) : (
                <EmptyState
                  title="無近期交割款"
                  description="T+0、T+1、T+2 皆無應收／應付交割款項。"
                  isCompact
                />
              )}
            </VStack>
          </Card>

          <Card padding={4}>
            <VStack gap={3}>
              <HStack justify="between" align="center">
                <Heading level={4}>電子／融資／融券交易額度</Heading>
                {limits?.stale ? (
                  <Badge variant="warning" label="盤後快取值 (08:30–15:00 更新)" />
                ) : (
                  <Badge variant="success" label="即時額度" />
                )}
              </HStack>
              {limits ? (
                <VStack gap={3}>
                  {limits.message ? (
                    <Text color="secondary" size="xsm">
                      {limits.message}
                    </Text>
                  ) : null}
                  <VStack gap={1}>
                    <HStack justify="between">
                      <Text size="sm">電子交易額度</Text>
                      <Text size="sm" hasTabularNumbers>
                        可用 {formatCurrency(limits.trading_available)} / 總額{' '}
                        {formatCurrency(limits.trading_limit)}
                      </Text>
                    </HStack>
                    <ProgressBar
                      label="電子交易已用額度"
                      isLabelHidden
                      value={limits.trading_used}
                      max={Math.max(1, limits.trading_limit)}
                      variant="accent"
                    />
                  </VStack>
                  <VStack gap={1}>
                    <HStack justify="between">
                      <Text size="sm">融資額度</Text>
                      <Text size="sm" hasTabularNumbers>
                        可用 {formatCurrency(limits.margin_available)} / 總額{' '}
                        {formatCurrency(limits.margin_limit)}
                      </Text>
                    </HStack>
                    <ProgressBar
                      label="融資已用額度"
                      isLabelHidden
                      value={limits.margin_used}
                      max={Math.max(1, limits.margin_limit)}
                      variant="accent"
                    />
                  </VStack>
                  <VStack gap={1}>
                    <HStack justify="between">
                      <Text size="sm">融券額度</Text>
                      <Text size="sm" hasTabularNumbers>
                        可用 {formatCurrency(limits.short_available)} / 總額{' '}
                        {formatCurrency(limits.short_limit)}
                      </Text>
                    </HStack>
                    <ProgressBar
                      label="融券已用額度"
                      isLabelHidden
                      value={limits.short_used}
                      max={Math.max(1, limits.short_limit)}
                      variant="accent"
                    />
                  </VStack>
                  {limits.updated_at ? (
                    <Text color="secondary" size="xsm">
                      最後更新：{limits.updated_at}
                    </Text>
                  ) : null}
                </VStack>
              ) : (
                <EmptyState
                  title="尚無交易額度資料"
                  description="永豐金 API 僅於交易日 08:30–15:00 提供額度查詢，盤後顯示最後快取值。"
                  isCompact
                />
              )}
            </VStack>
          </Card>
        </Grid>
      ) : null}
    </VStack>
  );
}
