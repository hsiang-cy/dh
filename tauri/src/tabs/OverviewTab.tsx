import { useCallback, useEffect, useMemo, useState } from 'react';
import type { EChartsOption } from 'echarts';
import { Badge } from '@astryxdesign/core/Badge';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { Card } from '@astryxdesign/core/Card';
import { DateInput } from '@astryxdesign/core/DateInput';
import { EmptyState } from '@astryxdesign/core/EmptyState';
import { Grid } from '@astryxdesign/core/Grid';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { ProgressBar } from '@astryxdesign/core/ProgressBar';
import { Section } from '@astryxdesign/core/Section';
import { Selector } from '@astryxdesign/core/Selector';
import { Spinner } from '@astryxdesign/core/Spinner';
import { Table } from '@astryxdesign/core/Table';
import { Text } from '@astryxdesign/core/Text';
import { TextInput } from '@astryxdesign/core/TextInput';
import { VStack } from '@astryxdesign/core/VStack';
import { EChartBox } from '../components/EChartBox';
import { KpiCard } from '../components/KpiCard';
import { PnlBadge, PnlValue } from '../components/PnlDisplay';
import type { DahowApiClient } from '../lib/api';
import { formatCurrency, formatNumber, formatPct, toIsoDate } from '../lib/format';
import type { ChartPalette } from '../lib/themeColors';
import type {
  MetaResponse,
  MonthlyPnlItem,
  NetWorthItem,
  OverviewKpis,
  RiskRadarRow,
  SettlementItem,
  SymbolPnlItem,
} from '../lib/types';

interface OverviewTabProps {
  api: DahowApiClient;
  meta: MetaResponse | null;
  refreshNonce: number;
  themeKey: string;
  onSelectSymbol: (code: string, region?: string) => void;
}

export function OverviewTab({
  api,
  meta,
  refreshNonce,
  themeKey,
  onSelectSymbol,
}: OverviewTabProps) {
  const [startDate, setStartDate] = useState<string>('');
  const [endDate, setEndDate] = useState<string>('');
  const [keyword, setKeyword] = useState<string>('');
  const [pnlFilter, setPnlFilter] = useState<string>('all');

  const [kpis, setKpis] = useState<OverviewKpis | null>(null);
  const [monthly, setMonthly] = useState<MonthlyPnlItem[]>([]);
  const [symbols, setSymbols] = useState<SymbolPnlItem[]>([]);
  const [netWorth, setNetWorth] = useState<NetWorthItem[]>([]);
  const [settlements, setSettlements] = useState<SettlementItem[]>([]);
  const [riskAlerts, setRiskAlerts] = useState<RiskRadarRow[]>([]);
  const [loading, setLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);

  const loadData = useCallback(async () => {
    setLoading(true);
    setError(null);
    const params = {
      start_date: startDate || undefined,
      end_date: endDate || undefined,
      keyword: keyword.trim() || undefined,
      pnl_filter: pnlFilter !== 'all' ? pnlFilter : undefined,
    };
    try {
      const [kpiRes, monthRes, symRes, nwRes, setRes, riskRes] = await Promise.all([
        api.getOverviewKpis(params),
        api.getOverviewMonthly(params),
        api.getOverviewSymbols(params),
        api.getOverviewNetWorth().catch(() => [] as NetWorthItem[]),
        api.getSettlements().catch(() => [] as SettlementItem[]),
        api.getRiskRadar().catch(() => [] as RiskRadarRow[]),
      ]);
      setKpis(kpiRes);
      setMonthly(Array.isArray(monthRes) ? monthRes : []);
      setSymbols(Array.isArray(symRes) ? symRes : []);
      setNetWorth(Array.isArray(nwRes) ? nwRes : []);
      setSettlements(Array.isArray(setRes) ? setRes : []);
      setRiskAlerts(
        Array.isArray(riskRes)
          ? riskRes.filter((r) =>
              Boolean(
                r.punish_status ||
                  r.notice_status ||
                  r.punish ||
                  r.notice ||
                  r.trading_suspended === 1,
              ),
            )
          : [],
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入總覽資料');
    } finally {
      setLoading(false);
    }
  }, [api, startDate, endDate, keyword, pnlFilter]);

  useEffect(() => {
    void loadData();
  }, [loadData, refreshNonce]);

  const monthlyChartOption = useCallback(
    (palette: ChartPalette): EChartsOption => {
      const ordered = [...monthly].sort((a, b) => a.month.localeCompare(b.month));
      return {
        tooltip: {
          trigger: 'axis',
          axisPointer: { type: 'cross' },
        },
        legend: {
          top: 0,
          textStyle: { color: palette.textSecondary },
        },
        grid: { left: 64, right: 64, top: 38, bottom: 32 },
        xAxis: {
          type: 'category',
          data: ordered.map((m) => m.month),
          axisLabel: { color: palette.textSecondary },
          axisLine: { lineStyle: { color: palette.border } },
        },
        yAxis: [
          {
            type: 'value',
            name: '月損益 (TWD)',
            nameTextStyle: { color: palette.textSecondary },
            axisLabel: { color: palette.textSecondary },
            splitLine: { lineStyle: { color: palette.border } },
          },
          {
            type: 'value',
            name: '累計損益',
            nameTextStyle: { color: palette.textSecondary },
            axisLabel: { color: palette.textSecondary },
            splitLine: { show: false },
          },
        ],
        series: [
          {
            name: '月已實現損益',
            type: 'bar',
            data: ordered.map((m) => ({
              value: Math.round(m.pnl),
              itemStyle: {
                color: m.pnl >= 0 ? palette.gain : palette.loss,
                borderRadius: m.pnl >= 0 ? [4, 4, 0, 0] : [0, 0, 4, 4],
              },
            })),
          },
          {
            name: '累計已實現損益',
            type: 'line',
            yAxisIndex: 1,
            smooth: true,
            symbolSize: 6,
            lineStyle: { color: palette.accent, width: 2 },
            itemStyle: { color: palette.accent },
            data: ordered.map((m) => Math.round(m.cum_pnl)),
          },
        ],
      };
    },
    [monthly],
  );

  const symbolChartOption = useCallback(
    (palette: ChartPalette): EChartsOption => {
      const sorted = [...symbols].sort((a, b) => b.pnl - a.pnl);
      const topPick =
        sorted.length <= 14 ? sorted : [...sorted.slice(0, 8), ...sorted.slice(-6)];
      const display = [...topPick].reverse();
      return {
        tooltip: {
          trigger: 'axis',
          axisPointer: { type: 'shadow' },
        },
        grid: { left: 16, right: 32, top: 16, bottom: 28, containLabel: true },
        xAxis: {
          type: 'value',
          axisLabel: { color: palette.textSecondary },
          splitLine: { lineStyle: { color: palette.border } },
        },
        yAxis: {
          type: 'category',
          data: display.map((s) => `${s.code} ${s.name || ''}`.trim()),
          axisLabel: { color: palette.textSecondary },
          axisLine: { lineStyle: { color: palette.border } },
        },
        series: [
          {
            name: '已實現損益 (TWD)',
            type: 'bar',
            data: display.map((s) => ({
              value: Math.round(s.pnl),
              itemStyle: {
                color: s.pnl >= 0 ? palette.gain : palette.loss,
                borderRadius: s.pnl >= 0 ? [0, 4, 4, 0] : [4, 0, 0, 4],
              },
            })),
          },
        ],
      };
    },
    [symbols],
  );

  const netWorthOption = useCallback(
    (palette: ChartPalette): EChartsOption => {
      const ordered = [...netWorth].sort((a, b) =>
        a.snapshot_date.localeCompare(b.snapshot_date),
      );
      return {
        tooltip: { trigger: 'axis' },
        legend: { top: 0, textStyle: { color: palette.textSecondary } },
        grid: { left: 68, right: 24, top: 36, bottom: 28 },
        xAxis: {
          type: 'category',
          data: ordered.map((n) => n.snapshot_date),
          axisLabel: { color: palette.textSecondary },
          axisLine: { lineStyle: { color: palette.border } },
        },
        yAxis: {
          type: 'value',
          axisLabel: { color: palette.textSecondary },
          splitLine: { lineStyle: { color: palette.border } },
        },
        series: [
          {
            name: '總資產估算',
            type: 'line',
            smooth: true,
            lineStyle: { color: palette.accent, width: 2 },
            itemStyle: { color: palette.accent },
            data: ordered.map((n) => Math.round((n.acc_balance || 0) + (n.total_market_value || 0))),
          },
          {
            name: '持股市值',
            type: 'line',
            smooth: true,
            lineStyle: { color: palette.gain, width: 2 },
            itemStyle: { color: palette.gain },
            data: ordered.map((n) => Math.round(n.total_market_value || 0)),
          },
        ],
      };
    },
    [netWorth],
  );

  const settlementTotal = useMemo(
    () => settlements.reduce((acc, s) => acc + (s.amount || 0), 0),
    [settlements],
  );

  const usageMb = meta?.usage_mb ?? 0;
  const usageLimitMb = meta?.usage_limit_mb ?? 500;
  const usageRatio = usageLimitMb > 0 ? Math.min(100, (usageMb / usageLimitMb) * 100) : 0;

  const symbolColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (row: SymbolPnlItem) => (
          <Button
            label={`${row.code} ${row.name || ''}`.trim()}
            size="sm"
            variant="ghost"
            onClick={() => onSelectSymbol(row.code, 'TW')}
          />
        ),
      },
      {
        key: 'trades',
        header: '筆數',
        align: 'end' as const,
        renderCell: (row: SymbolPnlItem) => (
          <Text hasTabularNumbers>{formatNumber(row.trades)}</Text>
        ),
      },
      {
        key: 'shares',
        header: '總股數',
        align: 'end' as const,
        renderCell: (row: SymbolPnlItem) => (
          <Text hasTabularNumbers>{formatNumber(row.shares)}</Text>
        ),
      },
      {
        key: 'buy_cost',
        header: '投入成本',
        align: 'end' as const,
        renderCell: (row: SymbolPnlItem) => (
          <Text hasTabularNumbers>{formatCurrency(row.buy_cost)}</Text>
        ),
      },
      {
        key: 'pnl',
        header: '已實現損益',
        align: 'end' as const,
        renderCell: (row: SymbolPnlItem) => <PnlValue value={row.pnl} />,
      },
      {
        key: 'return_pct',
        header: '報酬率',
        align: 'end' as const,
        renderCell: (row: SymbolPnlItem) => <PnlBadge value={row.return_pct} mode="pct" />,
      },
      {
        key: 'avg_holding_days',
        header: '平均持有天數',
        align: 'end' as const,
        renderCell: (row: SymbolPnlItem) => (
          <Text hasTabularNumbers>
            {row.avg_holding_days !== null && row.avg_holding_days !== undefined
              ? `${row.avg_holding_days.toFixed(1)} 天`
              : '—'}
          </Text>
        ),
      },
      {
        key: 'fees_and_tax',
        header: '稅費合計',
        align: 'end' as const,
        renderCell: (row: SymbolPnlItem) => (
          <Text color="secondary" hasTabularNumbers>
            {formatCurrency(row.fees_and_tax)}
          </Text>
        ),
      },
    ],
    [onSelectSymbol],
  );

  return (
    <VStack gap={5}>
      <HStack justify="between" align="end" wrap="wrap" gap={3}>
        <VStack gap={1}>
          <Heading level={2}>投資組合總覽</Heading>
          <Text color="secondary" size="sm">
            台股紅漲／紅賺、綠跌／綠賠語意 · 專注損益、報酬率、盈虧比與持有週期分析
          </Text>
        </VStack>
        <HStack gap={2} wrap="wrap" align="end">
          <DateInput
            label="起始日"
            size="sm"
            value={toIsoDate(startDate)}
            onChange={(v) => setStartDate(v || '')}
            hasClear
            width={150}
          />
          <DateInput
            label="結束日"
            size="sm"
            value={toIsoDate(endDate)}
            onChange={(v) => setEndDate(v || '')}
            hasClear
            width={150}
          />
          <TextInput
            label="標的關鍵字"
            size="sm"
            placeholder="代碼或名稱"
            value={keyword}
            onChange={setKeyword}
            hasClear
            width={160}
          />
          <Selector
            label="損益篩選"
            size="sm"
            value={pnlFilter}
            onChange={(v) => setPnlFilter(v || 'all')}
            options={[
              { value: 'all', label: '全部交易' },
              { value: 'win', label: '僅獲利交易' },
              { value: 'loss', label: '僅虧損交易' },
            ]}
            width={140}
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

      {error ? <Banner status="error" title="載入總覽失敗" description={error} /> : null}

      {riskAlerts.length > 0 ? (
        <Banner
          status="warning"
          title={`風控警示：${riskAlerts.length} 檔持股／自選股列入處置或注意名單`}
          description={riskAlerts
            .slice(0, 6)
            .map(
              (r) =>
                `${r.code} ${r.name || ''} (${r.punish_status || r.notice_status || r.punish || r.notice || '暫停交易'})`,
            )
            .join(' · ')}
        />
      ) : null}

      {loading && !kpis ? (
        <HStack justify="center" padding={8}>
          <Spinner size="lg" label="正在載入總覽數據…" />
        </HStack>
      ) : (
        <>
          <Grid columns={{ minWidth: 220, max: 3 }} gap={3}>
            <KpiCard
              label="已實現總損益"
              value={<PnlValue value={kpis?.total_pnl} size="2xl" weight="bold" />}
              badge={<PnlBadge value={kpis?.total_return_pct} mode="pct" />}
              subtext={`總投入成本 ${formatCurrency(kpis?.total_cost)}`}
            />
            <KpiCard
              label="盈虧比與交易統計"
              value={
                kpis?.profit_factor !== null && kpis?.profit_factor !== undefined
                  ? kpis.profit_factor.toFixed(2)
                  : '—'
              }
              badge={<Badge variant="neutral" label={`${kpis?.trade_count ?? 0} 筆 / ${kpis?.symbol_count ?? 0} 檔`} />}
              subtext={`毛利 ${formatCurrency(kpis?.gross_profit)} · 毛損 ${formatCurrency(kpis?.gross_loss)}`}
            />
            <KpiCard
              label="平均持有天數與稅費"
              value={
                kpis?.avg_holding_days !== null && kpis?.avg_holding_days !== undefined
                  ? `${kpis.avg_holding_days.toFixed(1)} 天`
                  : '—'
              }
              subtext={`手續費 ${formatCurrency(kpis?.total_fee)} · 證交稅 ${formatCurrency(kpis?.total_tax)}`}
            />
            <KpiCard
              label="未實現損益與含息"
              value={
                <PnlValue
                  value={kpis?.pos_pnl ?? kpis?.pos_unrealized_pnl}
                  size="2xl"
                  weight="bold"
                />
              }
              badge={
                (kpis?.pos_ex_div ?? kpis?.pos_ex_dividends) ? (
                  <Badge
                    variant="red"
                    label={`除息 ${formatCurrency(kpis?.pos_ex_div ?? kpis?.pos_ex_dividends)}`}
                  />
                ) : undefined
              }
              subtext={`持股市值 ${formatCurrency(kpis?.pos_mv ?? kpis?.pos_market_value)} · 成本 ${formatCurrency(kpis?.pos_cost)}`}
            />
            <KpiCard
              label="帳戶餘額與待交割"
              value={formatCurrency(kpis?.acc_balance ?? meta?.acc_balance)}
              badge={
                settlements.length > 0 ? (
                  <PnlBadge value={settlementTotal} mode="currency" />
                ) : undefined
              }
              subtext={
                settlements.length > 0
                  ? settlements
                      .map((s) => `T+${s.t_day} ${formatCurrency(s.amount, true)}`)
                      .join(' · ')
                  : '尚無待交割款紀錄'
              }
            />
            <KpiCard
              label="每日查詢流量額度"
              value={`${usageMb.toFixed(1)} / ${usageLimitMb} MB`}
              badge={
                <Badge
                  variant={usageRatio >= 80 ? 'warning' : 'info'}
                  label={`連線 ${meta?.connections ?? 0}/5`}
                />
              }
              subtext={
                <ProgressBar
                  label="500MB 查詢額度"
                  isLabelHidden
                  value={usageRatio}
                  max={100}
                  variant={usageRatio >= 80 ? 'warning' : 'accent'}
                />
              }
            />
          </Grid>

          <Grid columns={{ minWidth: 420, max: 2 }} gap={4}>
            <Card padding={4}>
              <VStack gap={3}>
                <HStack justify="between" align="center">
                  <Heading level={4}>月度已實現損益與累計走勢</Heading>
                  <Text color="secondary" size="xsm">
                    紅賺／綠賠 · 雙軸統計
                  </Text>
                </HStack>
                {monthly.length > 0 ? (
                  <EChartBox buildOption={monthlyChartOption} height={320} themeKey={themeKey} />
                ) : (
                  <EmptyState
                    title="尚無月度損益資料"
                    description="請點擊右上角「資料同步」載入已實現損益歷史。"
                    isCompact
                  />
                )}
              </VStack>
            </Card>

            <Card padding={4}>
              <VStack gap={3}>
                <HStack justify="between" align="center">
                  <Heading level={4}>各標的已實現損益排行</Heading>
                  <Text color="secondary" size="xsm">
                    前段獲利與尾端虧損對照
                  </Text>
                </HStack>
                {symbols.length > 0 ? (
                  <EChartBox buildOption={symbolChartOption} height={320} themeKey={themeKey} />
                ) : (
                  <EmptyState
                    title="尚無標的排行資料"
                    description="同步已實現損益後即可檢視各標的損益貢獻。"
                    isCompact
                  />
                )}
              </VStack>
            </Card>
          </Grid>

          {netWorth.length > 1 ? (
            <Card padding={4}>
              <VStack gap={3}>
                <HStack justify="between" align="center">
                  <Heading level={4}>歷史資產淨值與持股市值走勢</Heading>
                  <Text color="secondary" size="xsm">
                    共 {netWorth.length} 筆帳戶快照
                  </Text>
                </HStack>
                <EChartBox buildOption={netWorthOption} height={240} themeKey={themeKey} />
              </VStack>
            </Card>
          ) : null}

          <Section padding={0}>
            <VStack gap={3}>
              <HStack justify="between" align="center">
                <Heading level={3}>標的損益統計明細 ({symbols.length} 檔)</Heading>
                {kpis ? (
                  <Text color="secondary" size="sm" hasTabularNumbers>
                    平均獲利 {formatCurrency(kpis.avg_win, true)} · 平均虧損{' '}
                    {formatCurrency(kpis.avg_loss, true)} · 報酬率{' '}
                    {formatPct(kpis.total_return_pct)}
                  </Text>
                ) : null}
              </HStack>
              <Table
                data={symbols}
                columns={symbolColumns}
                idKey="code"
                density="compact"
                hasHover
                isStriped
                emptyState={
                  <EmptyState
                    title="無符合條件的標的"
                    description="調整日期區間或關鍵字後重新查詢。"
                    isCompact
                  />
                }
              />
            </VStack>
          </Section>
        </>
      )}
    </VStack>
  );
}
