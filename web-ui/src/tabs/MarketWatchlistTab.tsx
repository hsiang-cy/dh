import { useCallback, useEffect, useMemo, useState } from 'react';
import { Badge } from '@astryxdesign/core/Badge';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { Card } from '@astryxdesign/core/Card';
import { DateInput } from '@astryxdesign/core/DateInput';
import { EmptyState } from '@astryxdesign/core/EmptyState';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { Selector } from '@astryxdesign/core/Selector';
import { Table } from '@astryxdesign/core/Table';
import { Tab, TabList } from '@astryxdesign/core/TabList';
import { Text } from '@astryxdesign/core/Text';
import { TextInput } from '@astryxdesign/core/TextInput';
import { VStack } from '@astryxdesign/core/VStack';
import { PnlBadge, PnlValue } from '../components/PnlDisplay';
import type { DahowApiClient } from '../lib/api';
import { buildCsvContent, formatCurrency, formatNumber, formatPrice, toIsoDate } from '../lib/format';
import { saveCsvFile } from '../lib/platform';
import type {
  DailyMarketBreadth,
  DailyQuoteRow,
  ScannerRow,
  WatchlistGroup,
  WatchlistItem,
} from '../lib/types';

interface MarketWatchlistTabProps {
  api: DahowApiClient;
  refreshNonce: number;
  onSelectSymbol: (code: string, region?: string) => void;
}

const SCANNER_OPTIONS = [
  { value: 'ChangePercentRank', label: '漲跌幅排行 (ChangePercentRank)' },
  { value: 'ChangePriceRank', label: '漲跌價排行 (ChangePriceRank)' },
  { value: 'DayRangeRank', label: '當日振幅排行 (DayRangeRank)' },
  { value: 'VolumeRank', label: '成交量排行 (VolumeRank)' },
  { value: 'AmountRank', label: '成交金額排行 (AmountRank)' },
  { value: 'TickCountRank', label: '成交筆數排行 (TickCountRank)' },
];

export function MarketWatchlistTab({
  api,
  refreshNonce,
  onSelectSymbol,
}: MarketWatchlistTabProps) {
  const [subTab, setSubTab] = useState<string>('scanners');

  // Scanners state
  const [scannerType, setScannerType] = useState<string>('AmountRank');
  const [scannerOrder, setScannerOrder] = useState<string>('desc');
  const [scannerDate, setScannerDate] = useState<string>('');
  const [scannerRows, setScannerRows] = useState<ScannerRow[]>([]);
  const [scannerLoading, setScannerLoading] = useState<boolean>(false);

  // Daily quotes state
  const [dqDate, setDqDate] = useState<string>('');
  const [dqMinAmount, setDqMinAmount] = useState<string>('100000000');
  const [dqMinAmplitude, setDqMinAmplitude] = useState<string>('0');
  const [dqSortBy, setDqSortBy] = useState<string>('amount_desc');
  const [dqKeyword, setDqKeyword] = useState<string>('');
  const [dqTradeDate, setDqTradeDate] = useState<string>('');
  const [dqTotal, setDqTotal] = useState<number>(0);
  const [dqBreadth, setDqBreadth] = useState<DailyMarketBreadth | null>(null);
  const [dqRows, setDqRows] = useState<DailyQuoteRow[]>([]);
  const [dqLoading, setDqLoading] = useState<boolean>(false);

  // Watchlists state
  const [watchlists, setWatchlists] = useState<WatchlistGroup[]>([]);
  const [activeGroupId, setActiveGroupId] = useState<number | null>(null);
  const [newGroupName, setNewGroupName] = useState<string>('');
  const [newCode, setNewCode] = useState<string>('');
  const [newRegion, setNewRegion] = useState<string>('TW');
  const [newSecType, setNewSecType] = useState<string>('STK');
  const [wlLoading, setWlLoading] = useState<boolean>(false);
  const [snapLoading, setSnapLoading] = useState<boolean>(false);

  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const loadScanners = useCallback(
    async (refresh = false) => {
      setScannerLoading(true);
      setError(null);
      try {
        const res = await api.getScanners({
          scanner_type: scannerType,
          count: 50,
          descending: scannerOrder === 'desc',
          refresh,
        });
        setScannerDate(res.trade_date || '');
        setScannerRows(Array.isArray(res.items) ? res.items : []);
      } catch (err) {
        setError(err instanceof Error ? err.message : '無法載入市場掃描器排行');
      } finally {
        setScannerLoading(false);
      }
    },
    [api, scannerType, scannerOrder],
  );

  const loadDailyQuotes = useCallback(async () => {
    setDqLoading(true);
    setError(null);
    try {
      const res = await api.getDailyQuotes({
        date: dqDate || undefined,
        min_amount: Number(dqMinAmount) || undefined,
        min_amplitude: Number(dqMinAmplitude) || undefined,
        sort_by: dqSortBy,
        limit: 200,
      });
      setDqTradeDate(res.trade_date || '');
      setDqTotal(res.total ?? 0);
      setDqBreadth(res.breadth ?? null);
      setDqRows(Array.isArray(res.items) ? res.items : []);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入全市場每日行情');
    } finally {
      setDqLoading(false);
    }
  }, [api, dqDate, dqMinAmount, dqMinAmplitude, dqSortBy]);

  const loadWatchlists = useCallback(async () => {
    setWlLoading(true);
    setError(null);
    try {
      const groups = await api.getWatchlists();
      const list = Array.isArray(groups) ? groups : [];
      setWatchlists(list);
      setActiveGroupId((prev) => {
        if (prev && list.some((g) => g.id === prev)) {
          return prev;
        }
        return list.length > 0 ? list[0].id : null;
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入自選股清單');
    } finally {
      setWlLoading(false);
    }
  }, [api]);

  useEffect(() => {
    if (subTab === 'scanners') {
      void loadScanners(false);
    } else if (subTab === 'daily_quotes') {
      void loadDailyQuotes();
    } else if (subTab === 'watchlists') {
      void loadWatchlists();
    }
  }, [subTab, loadScanners, loadDailyQuotes, loadWatchlists, refreshNonce]);

  const activeGroup = useMemo(
    () => watchlists.find((g) => g.id === activeGroupId) || null,
    [watchlists, activeGroupId],
  );

  const handleCreateGroup = async () => {
    const trimmed = newGroupName.trim();
    if (!trimmed) return;
    setError(null);
    try {
      const created = await api.createWatchlist(trimmed);
      setNewGroupName('');
      await loadWatchlists();
      if (created?.id) {
        setActiveGroupId(created.id);
      }
      setNotice(`已建立自選群組「${trimmed}」`);
    } catch (err) {
      setError(err instanceof Error ? err.message : '建立自選群組失敗');
    }
  };

  const handleDeleteGroup = async () => {
    if (!activeGroup) return;
    setError(null);
    try {
      await api.deleteWatchlist(activeGroup.id);
      setNotice(`已刪除自選群組「${activeGroup.name}」`);
      await loadWatchlists();
    } catch (err) {
      setError(err instanceof Error ? err.message : '刪除群組失敗');
    }
  };

  const handleAddWatchlistItem = async () => {
    if (!activeGroup) {
      setError('請先建立或選擇一個自選群組。');
      return;
    }
    const code = newCode.trim().toUpperCase();
    if (!code) return;
    setError(null);
    try {
      await api.addWatchlistItem(activeGroup.id, {
        region: newRegion,
        security_type: newSecType,
        code,
      });
      setNewCode('');
      await loadWatchlists();
      setNotice(`已加入自選標的 ${code} (${newRegion}/${newSecType})`);
    } catch (err) {
      setError(err instanceof Error ? err.message : '新增自選標的失敗');
    }
  };

  const handleRemoveWatchlistItem = useCallback(
    async (item: WatchlistItem) => {
      if (!activeGroup) return;
      try {
        await api.deleteWatchlistItem(activeGroup.id, item.code, {
          region: item.region,
          security_type: item.security_type,
        });
        await loadWatchlists();
      } catch (err) {
        setError(err instanceof Error ? err.message : '移除自選標的失敗');
      }
    },
    [api, activeGroup, loadWatchlists],
  );

  const handleRefreshGroupSnapshots = async () => {
    if (!activeGroup || activeGroup.items.length === 0) return;
    setSnapLoading(true);
    setError(null);
    try {
      const res = await api.refreshSnapshots(
        activeGroup.items.map((it) => ({
          region: it.region,
          security_type: it.security_type,
          code: it.code,
        })),
      );
      await loadWatchlists();
      setNotice(
        res.offline
          ? '目前為離線模式（未設定 Shioaji 金鑰），已保留最新本地快取快照。'
          : `已批量更新 ${res.refreshed} 檔自選股最新快照（單次批次不輪詢）`,
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : '更新快照失敗');
    } finally {
      setSnapLoading(false);
    }
  };

  const filteredDqRows = useMemo(() => {
    const q = dqKeyword.trim().toUpperCase();
    if (!q) return dqRows;
    return dqRows.filter(
      (r) => r.code.toUpperCase().includes(q) || (r.name || '').toUpperCase().includes(q),
    );
  }, [dqRows, dqKeyword]);

  const handleExportDqCsv = async () => {
    const csv = buildCsvContent(
      ['日期', '代碼', '名稱', '開盤', '最高', '最低', '收盤', '振幅%', '成交量', '成交筆數', '成交額'],
      filteredDqRows.map((r) => [
        r.trade_date,
        r.code,
        r.name || '',
        r.open,
        r.high,
        r.low,
        r.close,
        r.amplitude_pct ?? '',
        r.volume,
        r.transactions,
        r.amount,
      ]),
    );
    const msg = await saveCsvFile(
      `dahow_daily_quotes_${new Date().toISOString().slice(0, 10)}.csv`,
      csv,
    );
    setNotice(msg);
  };

  const scannerColumns = useMemo(
    () => [
      {
        key: 'rank_pos',
        header: '#',
        renderCell: (row: ScannerRow) => (
          <Text color="secondary" hasTabularNumbers>
            {row.rank_pos ?? '—'}
          </Text>
        ),
      },
      {
        key: 'code',
        header: '標的',
        renderCell: (row: ScannerRow) => (
          <Button
            label={`${row.code} ${(row.name || '').trim()}`.trim()}
            size="sm"
            variant="ghost"
            onClick={() => onSelectSymbol(row.code, 'TW')}
          />
        ),
      },
      {
        key: 'close',
        header: '成交價',
        align: 'end' as const,
        renderCell: (row: ScannerRow) => (
          <Text weight="semibold" hasTabularNumbers>
            {formatPrice(row.close)}
          </Text>
        ),
      },
      {
        key: 'change_price',
        header: '漲跌',
        align: 'end' as const,
        renderCell: (row: ScannerRow) => (
          <PnlValue value={row.change_price} mode="number" decimals={2} />
        ),
      },
      {
        key: 'change_rate',
        header: '漲跌幅',
        align: 'end' as const,
        renderCell: (row: ScannerRow) => {
          const prevClose =
            row.close !== null &&
            row.close !== undefined &&
            row.change_price !== null &&
            row.change_price !== undefined
              ? row.close - row.change_price
              : null;
          const rate =
            row.change_rate !== null && row.change_rate !== undefined
              ? row.change_rate
              : prevClose && prevClose > 0 && row.change_price !== null && row.change_price !== undefined
                ? (row.change_price / prevClose) * 100
                : null;
          return rate !== null ? (
            <PnlBadge value={rate} mode="pct" />
          ) : (
            <Text color="secondary">—</Text>
          );
        },
      },
      {
        key: 'total_volume',
        header: '成交量(張)',
        align: 'end' as const,
        renderCell: (row: ScannerRow) => (
          <Text hasTabularNumbers>{formatNumber(row.total_volume)}</Text>
        ),
      },
      {
        key: 'total_amount',
        header: '成交額(億)',
        align: 'end' as const,
        renderCell: (row: ScannerRow) => (
          <Text hasTabularNumbers>
            {row.total_amount ? (row.total_amount / 1e8).toFixed(2) : '—'}
          </Text>
        ),
      },
      {
        key: 'volume_ratio',
        header: '量比',
        align: 'end' as const,
        renderCell: (row: ScannerRow) => (
          <Text hasTabularNumbers>
            {row.volume_ratio !== null && row.volume_ratio !== undefined
              ? row.volume_ratio.toFixed(2)
              : '—'}
          </Text>
        ),
      },
    ],
    [onSelectSymbol],
  );

  const dqColumns = useMemo(
    () => [
      { key: 'trade_date', header: '日期' },
      {
        key: 'code',
        header: '標的',
        renderCell: (row: DailyQuoteRow) => (
          <Button
            label={`${row.code} ${row.name || ''}`.trim()}
            size="sm"
            variant="ghost"
            onClick={() => onSelectSymbol(row.code, 'TW')}
          />
        ),
      },
      {
        key: 'open',
        header: '開盤',
        align: 'end' as const,
        renderCell: (r: DailyQuoteRow) => <Text hasTabularNumbers>{formatPrice(r.open)}</Text>,
      },
      {
        key: 'high',
        header: '最高',
        align: 'end' as const,
        renderCell: (r: DailyQuoteRow) => <Text hasTabularNumbers>{formatPrice(r.high)}</Text>,
      },
      {
        key: 'low',
        header: '最低',
        align: 'end' as const,
        renderCell: (r: DailyQuoteRow) => <Text hasTabularNumbers>{formatPrice(r.low)}</Text>,
      },
      {
        key: 'close',
        header: '收盤',
        align: 'end' as const,
        renderCell: (r: DailyQuoteRow) => (
          <Text weight="semibold" hasTabularNumbers>
            {formatPrice(r.close)}
          </Text>
        ),
      },
      {
        key: 'change_pct',
        header: '日內漲跌%',
        align: 'end' as const,
        renderCell: (r: DailyQuoteRow) => {
          const chg =
            r.change_pct !== undefined
              ? r.change_pct
              : r.open > 0
                ? ((r.close - r.open) / r.open) * 100
                : 0;
          return <PnlBadge value={chg} mode="pct" />;
        },
      },
      {
        key: 'amplitude_pct',
        header: '振幅%',
        align: 'end' as const,
        renderCell: (r: DailyQuoteRow) => {
          const amp =
            r.amplitude_pct !== undefined
              ? r.amplitude_pct
              : r.open > 0
                ? ((r.high - r.low) / r.open) * 100
                : 0;
          return <Text hasTabularNumbers>{amp.toFixed(2)}%</Text>;
        },
      },
      {
        key: 'volume',
        header: '成交量(張)',
        align: 'end' as const,
        renderCell: (r: DailyQuoteRow) => <Text hasTabularNumbers>{formatNumber(r.volume)}</Text>,
      },
      {
        key: 'amount',
        header: '成交額(億)',
        align: 'end' as const,
        renderCell: (r: DailyQuoteRow) => (
          <Text hasTabularNumbers>{(r.amount / 1e8).toFixed(2)}</Text>
        ),
      },
    ],
    [onSelectSymbol],
  );

  const wlColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (item: WatchlistItem) => (
          <HStack gap={1.5} align="center">
            <Badge variant={item.region === 'US' ? 'blue' : 'neutral'} label={item.region} />
            <Button
              label={`${item.code} ${item.name || item.snapshot?.name || ''}`.trim()}
              size="sm"
              variant="ghost"
              onClick={() => onSelectSymbol(item.code, item.region)}
            />
          </HStack>
        ),
      },
      {
        key: 'close',
        header: '最新價',
        align: 'end' as const,
        renderCell: (item: WatchlistItem) => (
          <Text weight="semibold" hasTabularNumbers>
            {formatPrice(item.snapshot?.close)}
          </Text>
        ),
      },
      {
        key: 'change_price',
        header: '漲跌',
        align: 'end' as const,
        renderCell: (item: WatchlistItem) => (
          <PnlValue value={item.snapshot?.change_price} mode="number" decimals={2} />
        ),
      },
      {
        key: 'change_rate',
        header: '漲跌幅',
        align: 'end' as const,
        renderCell: (item: WatchlistItem) => (
          <PnlBadge value={item.snapshot?.change_rate} mode="pct" />
        ),
      },
      {
        key: 'total_volume',
        header: '總量',
        align: 'end' as const,
        renderCell: (item: WatchlistItem) => (
          <Text hasTabularNumbers>{formatNumber(item.snapshot?.total_volume)}</Text>
        ),
      },
      {
        key: 'total_amount',
        header: '成交額',
        align: 'end' as const,
        renderCell: (item: WatchlistItem) => (
          <Text hasTabularNumbers>{formatCurrency(item.snapshot?.total_amount)}</Text>
        ),
      },
      {
        key: 'volume_ratio',
        header: '量比',
        align: 'end' as const,
        renderCell: (item: WatchlistItem) => (
          <Text hasTabularNumbers>
            {item.snapshot?.volume_ratio !== null && item.snapshot?.volume_ratio !== undefined
              ? item.snapshot.volume_ratio.toFixed(2)
              : '—'}
          </Text>
        ),
      },
      {
        key: 'actions',
        header: '操作',
        align: 'end' as const,
        renderCell: (item: WatchlistItem) => (
          <Button
            label="移除"
            size="sm"
            variant="ghost"
            onClick={() => void handleRemoveWatchlistItem(item)}
          />
        ),
      },
    ],
    [handleRemoveWatchlistItem, onSelectSymbol],
  );

  return (
    <VStack gap={5}>
      <VStack gap={1}>
        <Heading level={2}>市場掃描與自選股</Heading>
        <Text color="secondary" size="sm">
          Shioaji 6 種市場掃描器排行榜、全市場每日行情篩選、本地 SQLite 自選群組（支援台股／美股／指數）與單鍵批量快照
        </Text>
      </VStack>

      {error ? <Banner status="error" title="操作失敗" description={error} /> : null}
      {notice ? (
        <Banner
          status="success"
          title="完成"
          description={notice}
          isDismissable
          onDismiss={() => setNotice(null)}
        />
      ) : null}

      <TabList value={subTab} onChange={setSubTab} hasDivider>
        <Tab value="scanners" label="6 種掃描器排行" />
        <Tab value="daily_quotes" label="全市場每日行情 (daily_quotes)" />
        <Tab value="watchlists" label="本地 SQLite 自選股清單" />
      </TabList>

      {subTab === 'scanners' ? (
        <VStack gap={4}>
          <Card padding={4}>
            <HStack gap={3} wrap="wrap" align="end">
              <Selector
                label="掃描排行種類"
                size="sm"
                value={scannerType}
                onChange={(v) => setScannerType(v || 'AmountRank')}
                options={SCANNER_OPTIONS}
                width={260}
              />
              <Selector
                label="排序方向"
                size="sm"
                value={scannerOrder}
                onChange={(v) => setScannerOrder(v || 'desc')}
                options={[
                  { value: 'desc', label: '由大到小（前 50 強）' },
                  { value: 'asc', label: '由小到大（後 50 名）' },
                ]}
                width={180}
              />
              <Button
                label="讀取快取"
                size="sm"
                variant="secondary"
                isLoading={scannerLoading}
                onClick={() => void loadScanners(false)}
              />
              <Button
                label="從 Shioaji 更新"
                size="sm"
                variant="primary"
                isLoading={scannerLoading}
                onClick={() => void loadScanners(true)}
              />
              {scannerDate ? (
                <Badge variant="neutral" label={`資料日 ${scannerDate} · ${scannerRows.length} 筆`} />
              ) : null}
            </HStack>
          </Card>

          <Table
            data={scannerRows}
            columns={scannerColumns}
            idKey={(r) => `${r.code}-${r.rank_pos ?? 0}`}
            density="compact"
            hasHover
            isStriped
            emptyState={
              <EmptyState
                title="尚無排行快取資料"
                description="請點擊「從 Shioaji 更新」抓取最新排行。"
                isCompact
              />
            }
          />
        </VStack>
      ) : null}

      {subTab === 'daily_quotes' ? (
        <VStack gap={4}>
          <Card padding={4}>
            <HStack gap={3} wrap="wrap" align="end">
              <DateInput
                label="交易日期"
                size="sm"
                value={toIsoDate(dqDate)}
                onChange={(v) => setDqDate(v || '')}
                hasClear
                width={150}
              />
              <TextInput
                label="最低成交額 (TWD)"
                size="sm"
                value={dqMinAmount}
                onChange={setDqMinAmount}
                width={150}
              />
              <TextInput
                label="最低振幅 (%)"
                size="sm"
                value={dqMinAmplitude}
                onChange={setDqMinAmplitude}
                width={120}
              />
              <Selector
                label="排序欄位"
                size="sm"
                value={dqSortBy}
                onChange={(v) => setDqSortBy(v || 'amount_desc')}
                options={[
                  { value: 'amount_desc', label: '成交金額' },
                  { value: 'volume_desc', label: '成交量' },
                  { value: 'amplitude_desc', label: '日內振幅' },
                  { value: 'change_desc', label: '日內漲跌幅' },
                  { value: 'close_desc', label: '收盤價' },
                ]}
                width={140}
              />
              <TextInput
                label="代碼／名稱過濾"
                size="sm"
                placeholder="即時過濾…"
                value={dqKeyword}
                onChange={setDqKeyword}
                hasClear
                width={160}
              />
              <Button
                label="查詢行情"
                size="sm"
                variant="primary"
                isLoading={dqLoading}
                onClick={() => void loadDailyQuotes()}
              />
              <Button
                label="匯出 CSV"
                size="sm"
                variant="secondary"
                isDisabled={filteredDqRows.length === 0}
                onClick={() => void handleExportDqCsv()}
              />
            </HStack>
          </Card>

          {dqTradeDate ? (
            <HStack gap={2} wrap="wrap" align="center">
              <Badge variant="neutral" label={`交易日 ${dqTradeDate}`} />
              <Badge variant="info" label={`符合 ${dqTotal} 檔（顯示 ${filteredDqRows.length} 檔）`} />
              {dqBreadth ? (
                <>
                  <Badge variant="red" label={`紅K ${dqBreadth.up_count}`} />
                  <Badge variant="green" label={`黑K ${dqBreadth.down_count}`} />
                  <Badge
                    variant="neutral"
                    label={`全市場成交額 ${(dqBreadth.total_amount / 1e8).toFixed(0)} 億`}
                  />
                </>
              ) : null}
            </HStack>
          ) : null}

          <Table
            data={filteredDqRows}
            columns={dqColumns}
            idKey={(r) => `${r.trade_date}-${r.code}`}
            density="compact"
            hasHover
            isStriped
            emptyState={
              <EmptyState
                title="無每日行情資料"
                description="請在同步面板勾選「全市場每日行情」同步後再進行條件篩選。"
                isCompact
              />
            }
          />
        </VStack>
      ) : null}

      {subTab === 'watchlists' ? (
        <VStack gap={4}>
          <Card padding={4}>
            <VStack gap={3}>
              <HStack gap={3} wrap="wrap" align="end" justify="between">
                <HStack gap={2} wrap="wrap" align="end">
                  <Selector
                    label="選擇自選群組"
                    size="sm"
                    value={activeGroupId !== null ? String(activeGroupId) : undefined}
                    onChange={(v) => setActiveGroupId(v ? Number(v) : null)}
                    options={watchlists.map((g) => ({
                      value: String(g.id),
                      label: `${g.name} (${g.items.length})`,
                    }))}
                    placeholder="尚無群組"
                    width={220}
                  />
                  <Button
                    label="單鍵更新群組快照"
                    size="sm"
                    variant="primary"
                    isLoading={snapLoading}
                    isDisabled={!activeGroup || activeGroup.items.length === 0}
                    onClick={() => void handleRefreshGroupSnapshots()}
                  />
                  <Button
                    label="刪除群組"
                    size="sm"
                    variant="ghost"
                    isDisabled={!activeGroup}
                    onClick={() => void handleDeleteGroup()}
                  />
                </HStack>

                <HStack gap={2} align="end">
                  <TextInput
                    label="新增群組名稱"
                    size="sm"
                    placeholder="例如：半導體觀察"
                    value={newGroupName}
                    onChange={setNewGroupName}
                    width={180}
                  />
                  <Button
                    label="建立群組"
                    size="sm"
                    variant="secondary"
                    isDisabled={!newGroupName.trim()}
                    onClick={() => void handleCreateGroup()}
                  />
                </HStack>
              </HStack>

              <HStack gap={2} wrap="wrap" align="end">
                <Selector
                  label="市場"
                  size="sm"
                  value={newRegion}
                  onChange={(v) => setNewRegion(v || 'TW')}
                  options={[
                    { value: 'TW', label: '台股 (TW)' },
                    { value: 'US', label: '美股 (US)' },
                  ]}
                  width={130}
                />
                <Selector
                  label="商品別"
                  size="sm"
                  value={newSecType}
                  onChange={(v) => setNewSecType(v || 'STK')}
                  options={[
                    { value: 'STK', label: '股票 / ETF (STK)' },
                    { value: 'IND', label: '指數 (IND)' },
                  ]}
                  width={160}
                />
                <TextInput
                  label="標的代碼"
                  size="sm"
                  placeholder="如 2330, IX0001, AAPL, NDX"
                  value={newCode}
                  onChange={setNewCode}
                  width={210}
                />
                <Button
                  label="加入自選"
                  size="sm"
                  variant="primary"
                  isLoading={wlLoading}
                  isDisabled={!activeGroup || !newCode.trim()}
                  onClick={() => void handleAddWatchlistItem()}
                />
              </HStack>
            </VStack>
          </Card>

          <Table
            data={activeGroup?.items || []}
            columns={wlColumns}
            idKey={(it) => `${it.region}-${it.security_type}-${it.code}`}
            density="compact"
            hasHover
            isStriped
            emptyState={
              <EmptyState
                title="自選群組目前為空"
                description="輸入台股、美股或指數代碼加入自選清單，並點擊「單鍵更新群組快照」取得最新報價。"
                isCompact
              />
            }
          />
        </VStack>
      ) : null}
    </VStack>
  );
}
