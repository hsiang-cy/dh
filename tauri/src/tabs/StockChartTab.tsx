import { useCallback, useEffect, useMemo, useState } from 'react';
import { Badge } from '@astryxdesign/core/Badge';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { Card } from '@astryxdesign/core/Card';
import { DateInput } from '@astryxdesign/core/DateInput';
import { Divider } from '@astryxdesign/core/Divider';
import { EmptyState } from '@astryxdesign/core/EmptyState';
import { Grid } from '@astryxdesign/core/Grid';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { Selector } from '@astryxdesign/core/Selector';
import { Spinner } from '@astryxdesign/core/Spinner';
import { Switch } from '@astryxdesign/core/Switch';
import { Table } from '@astryxdesign/core/Table';
import { Text } from '@astryxdesign/core/Text';
import { TextInput } from '@astryxdesign/core/TextInput';
import { VStack } from '@astryxdesign/core/VStack';
import { CandlestickChart } from '../components/CandlestickChart';
import { KpiCard } from '../components/KpiCard';
import { PnlBadge, PnlValue } from '../components/PnlDisplay';
import type { DahowApiClient } from '../lib/api';
import {
  formatIsoDateOffset,
  formatNumber,
  formatPrice,
  formatTimestamp,
  toIsoDate,
} from '../lib/format';
import type {
  ContractInfoResponse,
  ContractSearchItem,
  KbarPoint,
  SnapshotData,
  TickRow,
} from '../lib/types';

interface StockChartTabProps {
  api: DahowApiClient;
  initialSymbol?: { code: string; region: string } | null;
  themeKey: string;
}

const QUICK_SYMBOLS: Array<{ code: string; region: string; security_type: string; label: string }> = [
  { code: '2330', region: 'TW', security_type: 'STK', label: '2330 台積電' },
  { code: '0050', region: 'TW', security_type: 'STK', label: '0050 元大台灣50' },
  { code: '2317', region: 'TW', security_type: 'STK', label: '2317 鴻海' },
  { code: 'IX0001', region: 'TW', security_type: 'IND', label: 'IX0001 加權指數' },
  { code: 'IX0043', region: 'TW', security_type: 'IND', label: 'IX0043 櫃買指數' },
  { code: 'AAPL', region: 'US', security_type: 'STK', label: 'AAPL (US)' },
  { code: 'NVDA', region: 'US', security_type: 'STK', label: 'NVDA (US)' },
  { code: 'NDX', region: 'US', security_type: 'IND', label: 'NDX (NASDAQ 100)' },
];

export function StockChartTab({ api, initialSymbol, themeKey }: StockChartTabProps) {
  const [region, setRegion] = useState<string>(initialSymbol?.region || 'TW');
  const [securityType, setSecurityType] = useState<string>('STK');
  const [code, setCode] = useState<string>(initialSymbol?.code || '2330');
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [searchResults, setSearchResults] = useState<ContractSearchItem[]>([]);
  const [searching, setSearching] = useState<boolean>(false);

  const [interval, setInterval] = useState<string>('1d');
  const [startDate, setStartDate] = useState<string>(formatIsoDateOffset(-90));
  const [endDate, setEndDate] = useState<string>(formatIsoDateOffset(0));
  const [showMa, setShowMa] = useState<boolean>(true);
  const [ticksDate, setTicksDate] = useState<string>(formatIsoDateOffset(0));

  const [info, setInfo] = useState<ContractInfoResponse | null>(null);
  const [snapshot, setSnapshot] = useState<SnapshotData | null>(null);
  const [kbars, setKbars] = useState<KbarPoint[]>([]);
  const [ticks, setTicks] = useState<TickRow[]>([]);

  const [loading, setLoading] = useState<boolean>(false);
  const [ticksLoading, setTicksLoading] = useState<boolean>(false);
  const [ticksNotice, setTicksNotice] = useState<string | null>(null);
  const [snapLoading, setSnapLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (initialSymbol?.code) {
      setCode(initialSymbol.code);
      setRegion(initialSymbol.region || 'TW');
      setSecurityType(
        initialSymbol.code.startsWith('IX') || initialSymbol.code === 'NDX' ? 'IND' : 'STK',
      );
    }
  }, [initialSymbol]);

  const loadSymbolData = useCallback(async () => {
    const cleanCode = code.trim().toUpperCase();
    if (!cleanCode) return;
    setLoading(true);
    setError(null);
    try {
      const [infoRes, kbarRes] = await Promise.all([
        api.getContractInfo(region, cleanCode, securityType).catch(() => null),
        api.getKbars({
          region,
          code: cleanCode,
          security_type: securityType,
          start: startDate || undefined,
          end: endDate || undefined,
          interval,
        }),
      ]);
      setInfo(infoRes);
      setSnapshot(infoRes?.snapshot ?? null);
      setKbars(Array.isArray(kbarRes) ? kbarRes : []);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入個股資料與 K 線');
    } finally {
      setLoading(false);
    }
  }, [api, region, securityType, code, startDate, endDate, interval]);

  useEffect(() => {
    void loadSymbolData();
  }, [loadSymbolData]);

  const handleSearch = async () => {
    const q = searchQuery.trim();
    if (!q) {
      setSearchResults([]);
      return;
    }
    setSearching(true);
    setError(null);
    try {
      const rows = await api.searchContracts(q, undefined, 20);
      setSearchResults(Array.isArray(rows) ? rows : []);
    } catch (err) {
      setError(err instanceof Error ? err.message : '搜尋商品檔失敗');
    } finally {
      setSearching(false);
    }
  };

  const handleRefreshSnapshot = async () => {
    const cleanCode = code.trim().toUpperCase();
    if (!cleanCode) return;
    setSnapLoading(true);
    setError(null);
    try {
      const res = await api.refreshSnapshots([
        { region, security_type: securityType, code: cleanCode },
      ]);
      if (Array.isArray(res.items) && res.items.length > 0) {
        setSnapshot(res.items[0]);
      } else if (res.offline) {
        setError('目前為離線模式（未設定 Shioaji 金鑰），無法即時刷新快照。');
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : '更新即時快照失敗');
    } finally {
      setSnapLoading(false);
    }
  };

  const handleLoadTicks = async () => {
    const cleanCode = code.trim().toUpperCase();
    if (!cleanCode) return;
    setTicksLoading(true);
    setTicksNotice(null);
    setError(null);
    try {
      const res = await api.getTicks({
        region,
        code: cleanCode,
        date: ticksDate || undefined,
      });
      const rows = Array.isArray(res.items) ? res.items : [];
      setTicks(rows);
      if (res.offline) {
        setTicksNotice('目前為離線模式（未設定 Shioaji 金鑰），無法連線抓取單日逐筆 Ticks。');
      } else {
        const quotaTxt =
          res.remaining_daily_quota !== undefined
            ? `（今日剩餘額度 ${res.remaining_daily_quota} 次）`
            : '';
        setTicksNotice(`已載入 ${res.date || ticksDate} 逐筆成交 ${rows.length} 筆${quotaTxt}`);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入歷史 Ticks 明細');
    } finally {
      setTicksLoading(false);
    }
  };

  const tickColumns = useMemo(
    () => [
      {
        key: 'ts',
        header: '時間',
        renderCell: (t: TickRow) => (
          <Text hasTabularNumbers>{t.time || formatTimestamp(t.ts)}</Text>
        ),
      },
      {
        key: 'close',
        header: '成交價',
        align: 'end' as const,
        renderCell: (t: TickRow) => (
          <Text weight="semibold" hasTabularNumbers>
            {formatPrice(t.close)}
          </Text>
        ),
      },
      {
        key: 'volume',
        header: '單量',
        align: 'end' as const,
        renderCell: (t: TickRow) => <Text hasTabularNumbers>{formatNumber(t.volume)}</Text>,
      },
      {
        key: 'bid_price',
        header: '委買價 / 量',
        align: 'end' as const,
        renderCell: (t: TickRow) => (
          <Text color="secondary" hasTabularNumbers>
            {formatPrice(t.bid_price)} ({formatNumber(t.bid_volume)})
          </Text>
        ),
      },
      {
        key: 'ask_price',
        header: '委賣價 / 量',
        align: 'end' as const,
        renderCell: (t: TickRow) => (
          <Text color="secondary" hasTabularNumbers>
            {formatPrice(t.ask_price)} ({formatNumber(t.ask_volume)})
          </Text>
        ),
      },
      {
        key: 'tick_type',
        header: '內外盤',
        align: 'end' as const,
        renderCell: (t: TickRow) => {
          const v = Number(t.tick_type);
          if (v === 1) return <Badge variant="red" label="外盤" />;
          if (v === 2) return <Badge variant="green" label="內盤" />;
          return <Badge variant="neutral" label="中性" />;
        },
      },
    ],
    [],
  );

  const marginLoanPct =
    info?.credit?.margin_loan_ratio ??
    (info?.margin_loan_ratio !== null && info?.margin_loan_ratio !== undefined
      ? info.margin_loan_ratio <= 2
        ? Math.round(info.margin_loan_ratio * 100)
        : info.margin_loan_ratio
      : null);
  const shortMarginPct =
    info?.credit?.short_margin_ratio ??
    (info?.short_margin_ratio !== null && info?.short_margin_ratio !== undefined
      ? info.short_margin_ratio <= 5
        ? Math.round(info.short_margin_ratio * 100)
        : info.short_margin_ratio
      : null);
  const marginUnitVal = info?.credit?.margin_unit ?? info?.margin_unit ?? null;
  const shortUnitVal = info?.credit?.short_unit ?? info?.short_unit ?? null;
  const shortStockSourceVal =
    typeof info?.short_stock_source === 'number'
      ? info.short_stock_source
      : (info?.short_stock_source?.short_stock_source ?? null);
  const hasPunishFlag = Boolean(info?.disposition_level || (info?.punish && info.punish.length > 0));
  const hasNoticeFlag = Boolean(info?.attention_flag || (info?.notice && info.notice.length > 0));

  return (
    <VStack gap={5}>
      <VStack gap={1}>
        <Heading level={2}>個股行情、規格健檢與 K 線圖</Heading>
        <Text color="secondary" size="sm">
          支援台股／美股／指數商品檔搜尋、即時快照、TradingView Lightweight Charts 日／分 K 線 + 成交量 + MA，以及單日逐筆 Ticks 查詢
        </Text>
      </VStack>

      <Card padding={4}>
        <VStack gap={3}>
          <HStack gap={2} wrap="wrap" align="end">
            <TextInput
              label="商品檔搜尋（台股／美股／指數）"
              size="sm"
              placeholder="輸入代碼或關鍵字，如 2330, 台積電, AAPL, NDX"
              value={searchQuery}
              onChange={setSearchQuery}
              hasClear
              width={280}
            />
            <Button
              label="搜尋商品檔"
              size="sm"
              variant="secondary"
              isLoading={searching}
              onClick={() => void handleSearch()}
            />
            <Selector
              label="市場"
              size="sm"
              value={region}
              onChange={(v) => setRegion(v || 'TW')}
              options={[
                { value: 'TW', label: '台股 (TW)' },
                { value: 'US', label: '美股 (US)' },
              ]}
              width={120}
            />
            <TextInput
              label="目前標的代碼"
              size="sm"
              value={code}
              onChange={(v) => setCode(v.toUpperCase())}
              width={120}
            />
            <Button
              label="載入行情"
              size="sm"
              variant="primary"
              isLoading={loading}
              onClick={() => void loadSymbolData()}
            />
            <Button
              label="刷新快照"
              size="sm"
              variant="secondary"
              isLoading={snapLoading}
              onClick={() => void handleRefreshSnapshot()}
            />
          </HStack>

          <HStack gap={1.5} wrap="wrap">
            {QUICK_SYMBOLS.map((item) => (
              <Button
                key={`${item.region}-${item.code}`}
                label={item.label}
                size="sm"
                variant={code === item.code && region === item.region ? 'primary' : 'ghost'}
                onClick={() => {
                  setRegion(item.region);
                  setSecurityType(item.security_type);
                  setCode(item.code);
                  setSearchResults([]);
                }}
              />
            ))}
          </HStack>

          {searchResults.length > 0 ? (
            <VStack gap={2}>
              <Divider />
              <Text size="sm" color="secondary">
                搜尋結果（點擊切換標的）：
              </Text>
              <HStack gap={2} wrap="wrap">
                {searchResults.map((c) => (
                  <Button
                    key={`${c.region}-${c.security_type}-${c.code}`}
                    label={`[${c.region}/${c.security_type}] ${c.code} ${c.name}`}
                    size="sm"
                    variant="secondary"
                    onClick={() => {
                      setRegion(c.region);
                      setSecurityType(c.security_type);
                      setCode(c.code);
                      setSearchResults([]);
                    }}
                  />
                ))}
              </HStack>
            </VStack>
          ) : null}
        </VStack>
      </Card>

      {error ? <Banner status="error" title="載入失敗" description={error} /> : null}

      <Grid columns={{ minWidth: 180, max: 5 }} gap={3}>
        <KpiCard
          label={`${region} ${code} ${info?.name || snapshot?.name || ''}`.trim()}
          value={formatPrice(snapshot?.close ?? info?.reference)}
          badge={<PnlBadge value={snapshot?.change_rate} mode="pct" />}
          subtext={
            <HStack gap={1.5} align="center">
              <Text size="xsm" color="secondary">
                漲跌
              </Text>
              <PnlValue value={snapshot?.change_price} mode="number" decimals={2} size="xsm" />
            </HStack>
          }
        />
        <KpiCard
          label="開／高／低"
          value={`${formatPrice(snapshot?.open)} / ${formatPrice(snapshot?.high)}`}
          subtext={`最低 ${formatPrice(snapshot?.low)} · 均價 ${formatPrice(snapshot?.average_price)}`}
        />
        <KpiCard
          label="總成交量／量比"
          value={formatNumber(snapshot?.total_volume)}
          subtext={`量比 ${snapshot?.volume_ratio?.toFixed(2) ?? '—'} · 昨量 ${formatNumber(snapshot?.yesterday_volume)}`}
        />
        <KpiCard
          label="最佳委買／委賣"
          value={`${formatPrice(snapshot?.buy_price)} / ${formatPrice(snapshot?.sell_price)}`}
          subtext={`買量 ${formatNumber(snapshot?.buy_volume)} · 賣量 ${formatNumber(snapshot?.sell_volume)}`}
        />
        <KpiCard
          label="參考價／漲跌停"
          value={formatPrice(info?.reference ?? snapshot?.reference)}
          subtext={
            region === 'TW'
              ? `漲停 ${formatPrice(info?.limit_up)} · 跌停 ${formatPrice(info?.limit_down)}`
              : `美股盤後 ${formatPrice(snapshot?.ext_close)}`
          }
        />
      </Grid>

      <Grid columns={{ minWidth: 340, max: 3 }} gap={4}>
        <Card padding={4}>
          <VStack gap={3}>
            <HStack justify="between" align="center" wrap="wrap" gap={2}>
              <Heading level={4}>
                K 線圖 ({code} · {interval})
              </Heading>
              <HStack gap={2} wrap="wrap" align="center">
                <Selector
                  label="K 線週期"
                  isLabelHidden
                  size="sm"
                  value={interval}
                  onChange={(v) => setInterval(v || '1d')}
                  options={[
                    { value: '1m', label: '1 分 K' },
                    { value: '5m', label: '5 分 K' },
                    { value: '15m', label: '15 分 K' },
                    { value: '60m', label: '60 分 K' },
                    { value: '1d', label: '日 K (1D)' },
                  ]}
                  width={120}
                />
                <DateInput
                  label="起"
                  isLabelHidden
                  size="sm"
                  value={toIsoDate(startDate)}
                  onChange={(v) => {
                    if (v) setStartDate(v);
                  }}
                  width={135}
                />
                <DateInput
                  label="迄"
                  isLabelHidden
                  size="sm"
                  value={toIsoDate(endDate)}
                  onChange={(v) => {
                    if (v) setEndDate(v);
                  }}
                  width={135}
                />
                <Switch label="MA5/MA20" size="sm" value={showMa} onChange={setShowMa} />
              </HStack>
            </HStack>

            {loading ? (
              <HStack justify="center" padding={8}>
                <Spinner size="lg" label="正在載入 K 線資料…" />
              </HStack>
            ) : kbars.length > 0 ? (
              <CandlestickChart data={kbars} height={380} themeKey={themeKey} showMa={showMa} />
            ) : (
              <EmptyState
                title="尚無 K 線資料"
                description="請調整日期區間或確認後端已連線 Shioaji／本地快取。"
                isCompact
              />
            )}
          </VStack>
        </Card>

        <Card padding={4}>
          <VStack gap={3}>
            <Heading level={4}>個股規格與籌碼健檢</Heading>
            {info ? (
              <VStack gap={2}>
                <HStack justify="between">
                  <Text color="secondary" size="sm">
                    交易所 / 幣別
                  </Text>
                  <Text size="sm">
                    {info.exchange || '—'} / {info.currency || '—'}
                  </Text>
                </HStack>
                <HStack justify="between">
                  <Text color="secondary" size="sm">
                    產業類別
                  </Text>
                  <Text size="sm">
                    {info.category || [info.industry_l1, info.industry_l2].filter(Boolean).join(' / ') || '—'}
                  </Text>
                </HStack>
                <Divider />
                {region === 'TW' ? (
                  <>
                    <HStack justify="between">
                      <Text color="secondary" size="sm">
                        現股當沖
                      </Text>
                      <Badge variant="info" label={info.day_trade || '—'} />
                    </HStack>
                    <HStack justify="between">
                      <Text color="secondary" size="sm">
                        融資成數 / 剩餘張
                      </Text>
                      <Text size="sm" hasTabularNumbers>
                        {marginLoanPct !== null ? `${marginLoanPct}%` : '—'} /{' '}
                        {formatNumber(marginUnitVal)}
                      </Text>
                    </HStack>
                    <HStack justify="between">
                      <Text color="secondary" size="sm">
                        融券成數 / 剩餘張
                      </Text>
                      <Text size="sm" hasTabularNumbers>
                        {shortMarginPct !== null ? `${shortMarginPct}%` : '—'} /{' '}
                        {formatNumber(shortUnitVal)}
                      </Text>
                    </HStack>
                    <HStack justify="between">
                      <Text color="secondary" size="sm">
                        或有券源
                      </Text>
                      <Text size="sm" hasTabularNumbers>
                        {formatNumber(shortStockSourceVal)}
                      </Text>
                    </HStack>
                    <HStack justify="between">
                      <Text color="secondary" size="sm">
                        監理旗標
                      </Text>
                      <HStack gap={1}>
                        {hasPunishFlag ? (
                          <Badge
                            variant="error"
                            label={
                              info.disposition_level
                                ? `處置 Lv.${info.disposition_level}`
                                : '處置股'
                            }
                          />
                        ) : null}
                        {hasNoticeFlag ? <Badge variant="warning" label="注意股" /> : null}
                        {!hasPunishFlag && !hasNoticeFlag ? (
                          <Badge variant="success" label="正常" />
                        ) : null}
                      </HStack>
                    </HStack>
                  </>
                ) : (
                  <>
                    <HStack justify="between">
                      <Text color="secondary" size="sm">
                        ETF 類別 / 發行商
                      </Text>
                      <Text size="sm">
                        {info.fund_category || '—'} / {info.fund_sponsor || '—'}
                      </Text>
                    </HStack>
                    <HStack justify="between">
                      <Text color="secondary" size="sm">
                        內扣費用率
                      </Text>
                      <Text size="sm" hasTabularNumbers>
                        {info.expense_ratio !== null && info.expense_ratio !== undefined
                          ? `${(info.expense_ratio * 100).toFixed(2)}%`
                          : '—'}
                      </Text>
                    </HStack>
                    <HStack justify="between">
                      <Text color="secondary" size="sm">
                        配息頻率
                      </Text>
                      <Text size="sm">{info.dividend_frequency || '—'}</Text>
                    </HStack>
                  </>
                )}
              </VStack>
            ) : (
              <EmptyState title="尚無個股規格資料" isCompact />
            )}
          </VStack>
        </Card>
      </Grid>

      <Card padding={4}>
        <VStack gap={3}>
          <HStack justify="between" align="end" wrap="wrap" gap={2}>
            <VStack gap={0.5}>
              <Heading level={4}>歷史逐筆成交明細 (Ticks)</Heading>
              <Text color="secondary" size="xsm">
                注意：Shioaji 盤中每日 Ticks 查詢上限為 10 次，建議於盤後或按需手動查詢
              </Text>
            </VStack>
            <HStack gap={2} align="end">
              <DateInput
                label="Ticks 日期"
                size="sm"
                value={toIsoDate(ticksDate)}
                onChange={(v) => {
                  if (v) setTicksDate(v);
                }}
                width={150}
              />
              <Button
                label="查詢單日 Ticks"
                size="sm"
                variant="secondary"
                isLoading={ticksLoading}
                onClick={() => void handleLoadTicks()}
              />
            </HStack>
          </HStack>

          {ticksNotice ? (
            <Banner status="info" title="Ticks 查詢狀態" description={ticksNotice} />
          ) : null}

          <Table
            data={ticks.slice(0, 200)}
            columns={tickColumns}
            idKey={(t) => `${t.ts}-${t.close}-${t.volume}`}
            density="compact"
            hasHover
            isStriped
            emptyState={
              <EmptyState
                title="尚未查詢 Ticks 明細"
                description="點擊「查詢單日 Ticks」載入最多前 200 筆逐筆成交紀錄。"
                isCompact
              />
            }
          />
        </VStack>
      </Card>
    </VStack>
  );
}
