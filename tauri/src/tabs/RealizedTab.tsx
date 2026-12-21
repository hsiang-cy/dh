import { useCallback, useEffect, useMemo, useState } from 'react';
import { Badge } from '@astryxdesign/core/Badge';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { Card } from '@astryxdesign/core/Card';
import { Collapsible } from '@astryxdesign/core/Collapsible';
import { DateInput } from '@astryxdesign/core/DateInput';
import { Divider } from '@astryxdesign/core/Divider';
import { EmptyState } from '@astryxdesign/core/EmptyState';
import { Grid } from '@astryxdesign/core/Grid';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { Selector } from '@astryxdesign/core/Selector';
import { Spinner } from '@astryxdesign/core/Spinner';
import { Table } from '@astryxdesign/core/Table';
import { Text } from '@astryxdesign/core/Text';
import { TextInput } from '@astryxdesign/core/TextInput';
import { VStack } from '@astryxdesign/core/VStack';
import { KpiCard } from '../components/KpiCard';
import { PnlBadge, PnlValue } from '../components/PnlDisplay';
import type { DahowApiClient } from '../lib/api';
import { buildCsvContent, formatCurrency, formatNumber, formatPrice, toIsoDate } from '../lib/format';
import { saveCsvFile } from '../lib/platform';
import type {
  RealizedDetailItem,
  RealizedItem,
  RealizedSummaryResponse,
  RealizedSummarySymbol,
} from '../lib/types';

interface RealizedTabProps {
  api: DahowApiClient;
  refreshNonce: number;
  onSelectSymbol: (code: string, region?: string) => void;
}

export function RealizedTab({ api, refreshNonce, onSelectSymbol }: RealizedTabProps) {
  const [startDate, setStartDate] = useState<string>('');
  const [endDate, setEndDate] = useState<string>('');
  const [keyword, setKeyword] = useState<string>('');
  const [pnlFilter, setPnlFilter] = useState<string>('all');
  const [sortBy, setSortBy] = useState<string>('date_desc');
  const [page, setPage] = useState<number>(1);
  const pageSize = 50;

  const [items, setItems] = useState<RealizedItem[]>([]);
  const [total, setTotal] = useState<number>(0);
  const [summary, setSummary] = useState<RealizedSummaryResponse | null>(null);
  const [selectedItem, setSelectedItem] = useState<RealizedItem | null>(null);
  const [details, setDetails] = useState<RealizedDetailItem[]>([]);
  const [loading, setLoading] = useState<boolean>(false);
  const [detailLoading, setDetailLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [exportMsg, setExportMsg] = useState<string | null>(null);

  const loadData = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [listRes, sumRes] = await Promise.all([
        api.getRealized({
          start_date: startDate || undefined,
          end_date: endDate || undefined,
          keyword: keyword.trim() || undefined,
          pnl_filter: pnlFilter !== 'all' ? pnlFilter : undefined,
          sort_by: sortBy,
          page,
          page_size: pageSize,
        }),
        api
          .getRealizedSummary({
            start_date: startDate || undefined,
            end_date: endDate || undefined,
          })
          .catch(() => null),
      ]);
      setItems(Array.isArray(listRes.items) ? listRes.items : []);
      setTotal(listRes.total ?? 0);
      setSummary(sumRes);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入已實現損益資料');
    } finally {
      setLoading(false);
    }
  }, [api, startDate, endDate, keyword, pnlFilter, sortBy, page]);

  useEffect(() => {
    void loadData();
  }, [loadData, refreshNonce]);

  const handleToggleDetails = useCallback(
    async (item: RealizedItem) => {
      if (selectedItem?.id === item.id) {
        setSelectedItem(null);
        setDetails([]);
        return;
      }
      setSelectedItem(item);
      setDetailLoading(true);
      try {
        const res = await api.getRealizedDetails(item.id);
        setDetails(Array.isArray(res) ? res : []);
      } catch {
        setDetails([]);
      } finally {
        setDetailLoading(false);
      }
    },
    [api, selectedItem],
  );

  const handleExportCsv = async () => {
    const csv = buildCsvContent(
      ['日期', '代碼', '名稱', '股數', '賣出價', '投入成本', '已實現損益', '報酬率%', '持有天數', '交易別'],
      items.map((r) => [
        r.date,
        r.code,
        r.name || '',
        r.quantity,
        r.sell_price ?? r.price ?? '',
        r.buy_cost ?? '',
        r.pnl,
        r.return_pct,
        r.holding_days ?? '',
        r.cond || '',
      ]),
    );
    const msg = await saveCsvFile(`dahow_realized_${new Date().toISOString().slice(0, 10)}.csv`, csv);
    setExportMsg(msg);
  };

  const columns = useMemo(
    () => [
      {
        key: 'date',
        header: '賣出日期',
        renderCell: (row: RealizedItem) => <Text hasTabularNumbers>{row.date}</Text>,
      },
      {
        key: 'code',
        header: '標的',
        renderCell: (row: RealizedItem) => (
          <Button
            label={`${row.code} ${row.name || ''}`.trim()}
            size="sm"
            variant="ghost"
            onClick={() => onSelectSymbol(row.code, 'TW')}
          />
        ),
      },
      {
        key: 'quantity',
        header: '股數',
        align: 'end' as const,
        renderCell: (row: RealizedItem) => (
          <Text hasTabularNumbers>{formatNumber(row.quantity)}</Text>
        ),
      },
      {
        key: 'sell_price',
        header: '賣出均價',
        align: 'end' as const,
        renderCell: (row: RealizedItem) => (
          <Text hasTabularNumbers>{formatPrice(row.sell_price ?? row.price)}</Text>
        ),
      },
      {
        key: 'buy_cost',
        header: '買進成本',
        align: 'end' as const,
        renderCell: (row: RealizedItem) => (
          <Text hasTabularNumbers>{formatCurrency(row.buy_cost)}</Text>
        ),
      },
      {
        key: 'pnl',
        header: '已實現損益',
        align: 'end' as const,
        renderCell: (row: RealizedItem) => <PnlValue value={row.pnl} />,
      },
      {
        key: 'return_pct',
        header: '報酬率',
        align: 'end' as const,
        renderCell: (row: RealizedItem) => <PnlBadge value={row.return_pct} mode="pct" />,
      },
      {
        key: 'holding_days',
        header: '持有天數',
        align: 'end' as const,
        renderCell: (row: RealizedItem) => (
          <Text hasTabularNumbers>
            {row.holding_days !== null && row.holding_days !== undefined
              ? `${row.holding_days} 天`
              : '—'}
          </Text>
        ),
      },
      {
        key: 'actions',
        header: '買進明細',
        align: 'end' as const,
        renderCell: (row: RealizedItem) => (
          <Button
            label={selectedItem?.id === row.id ? '收合明細' : '展開明細'}
            size="sm"
            variant={selectedItem?.id === row.id ? 'primary' : 'secondary'}
            onClick={() => void handleToggleDetails(row)}
          />
        ),
      },
    ],
    [selectedItem, handleToggleDetails, onSelectSymbol],
  );

  const detailColumns = useMemo(
    () => [
      {
        key: 'buy_date',
        header: '買進日期',
        renderCell: (d: RealizedDetailItem) => (
          <Text hasTabularNumbers>{d.buy_date || d.date || '—'}</Text>
        ),
      },
      {
        key: 'quantity',
        header: '股數',
        align: 'end' as const,
        renderCell: (d: RealizedDetailItem) => (
          <Text hasTabularNumbers>{formatNumber(d.quantity)}</Text>
        ),
      },
      {
        key: 'buy_price',
        header: '買進單價',
        align: 'end' as const,
        renderCell: (d: RealizedDetailItem) => (
          <Text hasTabularNumbers>{formatPrice(d.buy_price ?? d.price)}</Text>
        ),
      },
      {
        key: 'cost',
        header: '成本',
        align: 'end' as const,
        renderCell: (d: RealizedDetailItem) => (
          <Text hasTabularNumbers>{formatCurrency(d.cost)}</Text>
        ),
      },
      {
        key: 'fee',
        header: '手續費',
        align: 'end' as const,
        renderCell: (d: RealizedDetailItem) => (
          <Text hasTabularNumbers>{formatCurrency(d.fee)}</Text>
        ),
      },
      {
        key: 'tax',
        header: '證交稅',
        align: 'end' as const,
        renderCell: (d: RealizedDetailItem) => (
          <Text hasTabularNumbers>{formatCurrency(d.tax)}</Text>
        ),
      },
      {
        key: 'ex_dividend_amt',
        header: '除權息調整',
        align: 'end' as const,
        renderCell: (d: RealizedDetailItem) => (
          <Text hasTabularNumbers>{formatCurrency(d.ex_dividend_amt)}</Text>
        ),
      },
      {
        key: 'trade_type',
        header: '交易別',
        renderCell: (d: RealizedDetailItem) => (
          <Badge variant="neutral" label={d.trade_type || d.cond || '現股'} />
        ),
      },
    ],
    [],
  );

  const summaryColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (r: RealizedSummarySymbol) => (
          <Text weight="medium">{`${r.code} ${r.name || ''}`.trim()}</Text>
        ),
      },
      {
        key: 'quantity',
        header: '股數',
        align: 'end' as const,
        renderCell: (r: RealizedSummarySymbol) => (
          <Text hasTabularNumbers>{formatNumber(r.quantity)}</Text>
        ),
      },
      {
        key: 'entry_price',
        header: '買進均價',
        align: 'end' as const,
        renderCell: (r: RealizedSummarySymbol) => (
          <Text hasTabularNumbers>{formatPrice(r.entry_price)}</Text>
        ),
      },
      {
        key: 'cover_price',
        header: '賣出均價',
        align: 'end' as const,
        renderCell: (r: RealizedSummarySymbol) => (
          <Text hasTabularNumbers>{formatPrice(r.cover_price)}</Text>
        ),
      },
      {
        key: 'buy_cost',
        header: '買進總成本',
        align: 'end' as const,
        renderCell: (r: RealizedSummarySymbol) => (
          <Text hasTabularNumbers>{formatCurrency(r.buy_cost)}</Text>
        ),
      },
      {
        key: 'sell_cost',
        header: '賣出淨額',
        align: 'end' as const,
        renderCell: (r: RealizedSummarySymbol) => (
          <Text hasTabularNumbers>{formatCurrency(r.sell_cost)}</Text>
        ),
      },
      {
        key: 'pnl',
        header: '彙總損益',
        align: 'end' as const,
        renderCell: (r: RealizedSummarySymbol) => <PnlValue value={r.pnl} />,
      },
      {
        key: 'pnl_pct',
        header: '報酬率',
        align: 'end' as const,
        renderCell: (r: RealizedSummarySymbol) => <PnlBadge value={r.pnl_pct} mode="pct" />,
      },
    ],
    [],
  );

  const totalPages = Math.max(1, Math.ceil(total / pageSize));

  return (
    <VStack gap={5}>
      <HStack justify="between" align="end" wrap="wrap" gap={3}>
        <VStack gap={1}>
          <Heading level={2}>已實現損益明細</Heading>
          <Text color="secondary" size="sm">
            支援條件篩選、排序、可展開買進配對明細卡片、官方期間彙總對帳與 UTF-8 BOM CSV 匯出
          </Text>
        </VStack>
        <HStack gap={2}>
          <Button
            label="匯出 CSV"
            size="sm"
            variant="secondary"
            isDisabled={items.length === 0}
            onClick={() => void handleExportCsv()}
          />
          <Button
            label="查詢"
            size="sm"
            variant="primary"
            isLoading={loading}
            onClick={() => {
              setPage(1);
              void loadData();
            }}
          />
        </HStack>
      </HStack>

      <Card padding={4}>
        <HStack gap={3} wrap="wrap" align="end">
          <DateInput
            label="起始日期"
            size="sm"
            value={toIsoDate(startDate)}
            onChange={(v) => {
              setStartDate(v || '');
              setPage(1);
            }}
            hasClear
            width={160}
          />
          <DateInput
            label="結束日期"
            size="sm"
            value={toIsoDate(endDate)}
            onChange={(v) => {
              setEndDate(v || '');
              setPage(1);
            }}
            hasClear
            width={160}
          />
          <TextInput
            label="代碼／名稱"
            size="sm"
            placeholder="例如 2330 或 台積電"
            value={keyword}
            onChange={(v) => {
              setKeyword(v);
              setPage(1);
            }}
            hasClear
            width={180}
          />
          <Selector
            label="損益方向"
            size="sm"
            value={pnlFilter}
            onChange={(v) => {
              setPnlFilter(v || 'all');
              setPage(1);
            }}
            options={[
              { value: 'all', label: '全部' },
              { value: 'win', label: '獲利 (紅)' },
              { value: 'loss', label: '虧損 (綠)' },
            ]}
            width={140}
          />
          <Selector
            label="排序依據"
            size="sm"
            value={sortBy}
            onChange={(v) => {
              setSortBy(v || 'date_desc');
              setPage(1);
            }}
            options={[
              { value: 'date_desc', label: '日期（新→舊）' },
              { value: 'date_asc', label: '日期（舊→新）' },
              { value: 'pnl_desc', label: '損益（高→低）' },
              { value: 'pnl_asc', label: '損益（低→高）' },
              { value: 'ratio_desc', label: '報酬率（高→低）' },
              { value: 'ratio_asc', label: '報酬率（低→高）' },
            ]}
            width={160}
          />
        </HStack>
      </Card>

      {error ? <Banner status="error" title="查詢失敗" description={error} /> : null}
      {exportMsg ? (
        <Banner
          status="success"
          title="CSV 匯出完成"
          description={exportMsg}
          isDismissable
          onDismiss={() => setExportMsg(null)}
        />
      ) : null}

      {summary?.total ? (
        <VStack gap={3}>
          <Grid columns={{ minWidth: 200, max: 4 }} gap={3}>
            <KpiCard
              label="官方期間彙總損益"
              value={<PnlValue value={summary.total.pnl} size="2xl" weight="bold" />}
              badge={<PnlBadge value={summary.total.pnl_pct} mode="pct" />}
            />
            <KpiCard
              label="彙總總股數"
              value={formatNumber(summary.total.quantity)}
              subtext="profit_loss_summary 對帳"
            />
            <KpiCard
              label="買進總成本"
              value={formatCurrency(summary.total.buy_cost ?? summary.total.entry_amount)}
            />
            <KpiCard
              label="賣出淨收入"
              value={formatCurrency(summary.total.sell_cost ?? summary.total.cover_amount)}
            />
          </Grid>

          {summary.by_symbol && summary.by_symbol.length > 0 ? (
            <Collapsible
              defaultIsOpen={false}
              trigger={
                <Text weight="semibold">
                  展開官方 profit_loss_summary 標的對帳表 ({summary.by_symbol.length} 檔)
                </Text>
              }
            >
              <Table
                data={summary.by_symbol}
                columns={summaryColumns}
                idKey={(r) => `${r.code}-${r.cond || 'cash'}`}
                density="compact"
                hasHover
              />
            </Collapsible>
          ) : null}
        </VStack>
      ) : null}

      {selectedItem ? (
        <Card padding={4} variant="muted">
          <VStack gap={3}>
            <HStack justify="between" align="center" wrap="wrap" gap={2}>
              <HStack gap={2} align="center">
                <Heading level={4}>
                  買進配對明細：{selectedItem.code} {selectedItem.name || ''}
                </Heading>
                <Badge variant="info" label={`賣出日 ${selectedItem.date}`} />
                <PnlBadge value={selectedItem.pnl} mode="currency" />
              </HStack>
              <Button
                label="關閉明細卡片"
                size="sm"
                variant="ghost"
                onClick={() => {
                  setSelectedItem(null);
                  setDetails([]);
                }}
              />
            </HStack>
            <Divider />
            {detailLoading ? (
              <HStack justify="center" padding={4}>
                <Spinner size="md" label="讀取買進配對明細…" />
              </HStack>
            ) : (
              <Table
                data={details}
                columns={detailColumns}
                idKey={(d) => `${d.buy_date || d.date}-${d.dseq || d.quantity}-${d.cost}`}
                density="compact"
                emptyState={
                  <EmptyState
                    title="尚未載入此筆買進明細"
                    description="請在增量同步抽屜勾選「補抓買進明細 (fetch_details)」後重新同步。"
                    isCompact
                  />
                }
              />
            )}
          </VStack>
        </Card>
      ) : null}

      <VStack gap={3}>
        <HStack justify="between" align="center">
          <Text color="secondary" size="sm" hasTabularNumbers>
            共 {total.toLocaleString('zh-TW')} 筆已實現紀錄 · 第 {page} / {totalPages} 頁
          </Text>
          <HStack gap={2}>
            <Button
              label="上一頁"
              size="sm"
              variant="secondary"
              isDisabled={page <= 1}
              onClick={() => setPage((p) => Math.max(1, p - 1))}
            />
            <Button
              label="下一頁"
              size="sm"
              variant="secondary"
              isDisabled={page >= totalPages}
              onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
            />
          </HStack>
        </HStack>

        <Table
          data={items}
          columns={columns}
          idKey="id"
          density="compact"
          hasHover
          isStriped
          emptyState={
            <EmptyState
              title="無已實現損益資料"
              description="請先執行資料同步或放寬篩選條件。"
              isCompact
            />
          }
        />
      </VStack>
    </VStack>
  );
}
