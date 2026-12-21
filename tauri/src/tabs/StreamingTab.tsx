import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Badge } from '@astryxdesign/core/Badge';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { Card } from '@astryxdesign/core/Card';
import { CheckboxInput } from '@astryxdesign/core/CheckboxInput';
import { EmptyState } from '@astryxdesign/core/EmptyState';
import { Grid } from '@astryxdesign/core/Grid';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { StatusDot } from '@astryxdesign/core/StatusDot';
import { Table } from '@astryxdesign/core/Table';
import { Text } from '@astryxdesign/core/Text';
import { TextInput } from '@astryxdesign/core/TextInput';
import { VStack } from '@astryxdesign/core/VStack';
import { PnlValue } from '../components/PnlDisplay';
import type { DahowApiClient } from '../lib/api';
import { formatNumber, formatPrice } from '../lib/format';
import type { StreamEventMessage, StreamTarget } from '../lib/types';

function toStreamTargets(codes: string[]): StreamTarget[] {
  return codes.map((code) => {
    const isUs = /^[A-Z][A-Z.-]*$/.test(code) && !code.startsWith('IX');
    const isIndex = code.startsWith('IX') || code === 'NDX';
    return {
      code,
      region: isUs ? 'US' : 'TW',
      security_type: isIndex ? 'IND' : 'STK',
    };
  });
}

interface StreamingTabProps {
  api: DahowApiClient;
}

type LiveQuoteRow = {
  code: string;
  close: number;
  change: number;
  volume: number;
  totalVolume: number;
  time: string;
  source: string;
};

type BidAskBook = {
  code: string;
  bidPrices: number[];
  bidVolumes: number[];
  askPrices: number[];
  askVolumes: number[];
  time: string;
};

export function StreamingTab({ api }: StreamingTabProps) {
  const [symbolsText, setSymbolsText] = useState<string>('2330, 2317, 0050');
  const [subTicks, setSubTicks] = useState<boolean>(true);
  const [subBidAsk, setSubBidAsk] = useState<boolean>(true);
  const [subOddLot, setSubOddLot] = useState<boolean>(false);
  const [subKbar, setSubKbar] = useState<boolean>(false);
  const [subIndex, setSubIndex] = useState<boolean>(true);
  const [subScanner, setSubScanner] = useState<boolean>(true);

  const [connected, setConnected] = useState<boolean>(false);
  const [submitting, setSubmitting] = useState<boolean>(false);
  const [activeSubCount, setActiveSubCount] = useState<number>(0);
  const [streamWarning, setStreamWarning] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const [quotesMap, setQuotesMap] = useState<Record<string, LiveQuoteRow>>({});
  const [booksMap, setBooksMap] = useState<Record<string, BidAskBook>>({});
  const [events, setEvents] = useState<StreamEventMessage[]>([]);
  const esRef = useRef<EventSource | null>(null);
  const seqRef = useRef<number>(0);

  const cleanupStream = useCallback(
    async (notifyBackend: boolean) => {
      esRef.current?.close();
      esRef.current = null;
      setConnected(false);
      if (notifyBackend) {
        try {
          await api.clearStreamSubscriptions();
          setActiveSubCount(0);
          setStreamWarning(null);
        } catch {
          // Ignore teardown errors when offline
        }
      }
    },
    [api],
  );

  // Automatic teardown when leaving tab or closing window
  useEffect(() => {
    const handleUnload = () => {
      esRef.current?.close();
    };
    window.addEventListener('beforeunload', handleUnload);
    return () => {
      window.removeEventListener('beforeunload', handleUnload);
      void cleanupStream(true);
    };
  }, [cleanupStream]);

  const handleStartStream = async () => {
    const codes = symbolsText
      .split(/[\s,]+/)
      .map((s) => s.trim().toUpperCase())
      .filter(Boolean);

    setSubmitting(true);
    setError(null);
    setStreamWarning(null);

    const targets = toStreamTargets(codes);
    const twTargets = targets.filter((t) => t.region === 'TW');

    try {
      const res = await api.updateStreamSubscriptions({
        ticks: subTicks ? targets : [],
        bidasks: subBidAsk ? targets : [],
        odd_lots: subOddLot ? twTargets : [],
        kbars: subKbar ? targets : [],
        index_streams: subIndex,
        index_codes: ['IX0001'],
        scanner_signals: subScanner
          ? ['bid_touch_limit_up', 'ask_touch_limit_down', 'trade_surge', 'trade_drop', 'volume_burst']
          : [],
        scanner_exchanges: ['TSE', 'OTC'],
      });
      setActiveSubCount(res.active_count ?? res.active_subscriptions ?? 0);
      if (res.warning) {
        setStreamWarning(res.warning);
      }

      esRef.current?.close();
      esRef.current = api.openStreamEvents({
        onOpen: () => {
          setConnected(true);
          setError(null);
        },
        onError: () => {
          setConnected(false);
        },
        onEvent: (eventType, payload) => {
          const nowStr = new Date().toLocaleTimeString('zh-TW', { hour12: false });
          seqRef.current += 1;
          const msg: StreamEventMessage = {
            id: `${seqRef.current}-${eventType}`,
            eventType,
            receivedAt: nowStr,
            payload,
          };

          setEvents((prev) => [msg, ...prev].slice(0, 120));

          const code = String(payload.code || payload.symbol || '');
          if (
            code &&
            (eventType === 'tick' ||
              eventType === 'odd_tick' ||
              eventType === 'us_tick' ||
              eventType === 'calc_index')
          ) {
            setQuotesMap((prev) => ({
              ...prev,
              [code]: {
                code,
                close: Number(payload.close ?? payload.price ?? 0),
                change: Number(payload.price_chg ?? payload.change_price ?? 0),
                volume: Number(payload.volume ?? 0),
                totalVolume: Number(payload.total_volume ?? payload.volume ?? 0),
                time: String(payload.time || payload.datetime || nowStr),
                source: eventType,
              },
            }));
          }

          if (code && eventType === 'bidask') {
            setBooksMap((prev) => ({
              ...prev,
              [code]: {
                code,
                bidPrices: Array.isArray(payload.bid_price)
                  ? (payload.bid_price as number[])
                  : [],
                bidVolumes: Array.isArray(payload.bid_volume)
                  ? (payload.bid_volume as number[])
                  : [],
                askPrices: Array.isArray(payload.ask_price)
                  ? (payload.ask_price as number[])
                  : [],
                askVolumes: Array.isArray(payload.ask_volume)
                  ? (payload.ask_volume as number[])
                  : [],
                time: String(payload.time || nowStr),
              },
            }));
          }
        },
      });
      setConnected(true);
    } catch (err) {
      setError(err instanceof Error ? err.message : '啟動即時串流失敗');
      setConnected(false);
    } finally {
      setSubmitting(false);
    }
  };

  const quoteRows = useMemo(() => Object.values(quotesMap), [quotesMap]);
  const bookList = useMemo(() => Object.values(booksMap), [booksMap]);

  const quoteColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (r: LiveQuoteRow) => (
          <HStack gap={1.5} align="center">
            <Text weight="semibold">{r.code}</Text>
            <Badge variant="neutral" label={r.source} />
          </HStack>
        ),
      },
      {
        key: 'close',
        header: '成交價',
        align: 'end' as const,
        renderCell: (r: LiveQuoteRow) => (
          <Text weight="bold" hasTabularNumbers>
            {formatPrice(r.close)}
          </Text>
        ),
      },
      {
        key: 'change',
        header: '漲跌',
        align: 'end' as const,
        renderCell: (r: LiveQuoteRow) => (
          <PnlValue value={r.change} mode="number" decimals={2} />
        ),
      },
      {
        key: 'volume',
        header: '單量',
        align: 'end' as const,
        renderCell: (r: LiveQuoteRow) => <Text hasTabularNumbers>{formatNumber(r.volume)}</Text>,
      },
      {
        key: 'totalVolume',
        header: '累計量',
        align: 'end' as const,
        renderCell: (r: LiveQuoteRow) => (
          <Text hasTabularNumbers>{formatNumber(r.totalVolume)}</Text>
        ),
      },
      {
        key: 'time',
        header: '時間',
        align: 'end' as const,
        renderCell: (r: LiveQuoteRow) => (
          <Text color="secondary" hasTabularNumbers>
            {r.time}
          </Text>
        ),
      },
    ],
    [],
  );

  const eventColumns = useMemo(
    () => [
      {
        key: 'receivedAt',
        header: '接收時間',
        renderCell: (e: StreamEventMessage) => (
          <Text color="secondary" hasTabularNumbers>
            {e.receivedAt}
          </Text>
        ),
      },
      {
        key: 'eventType',
        header: '頻道',
        renderCell: (e: StreamEventMessage) => (
          <Badge
            variant={
              e.eventType === 'scanner_signal'
                ? 'warning'
                : e.eventType === 'odd_tick'
                  ? 'purple'
                  : 'info'
            }
            label={e.eventType}
          />
        ),
      },
      {
        key: 'code',
        header: '標的',
        renderCell: (e: StreamEventMessage) => (
          <Text weight="semibold">
            {String(e.payload.code || e.payload.symbol || e.payload.scanner_id || '—')}
          </Text>
        ),
      },
      {
        key: 'detail',
        header: '訊號內容',
        renderCell: (e: StreamEventMessage) => (
          <Text size="sm" hasTabularNumbers>
            {JSON.stringify(e.payload).slice(0, 140)}
          </Text>
        ),
      },
    ],
    [],
  );

  return (
    <VStack gap={5}>
      <HStack justify="between" align="center" wrap="wrap" gap={3}>
        <VStack gap={1}>
          <Heading level={2}>零流量即時串流監控 (SSE)</Heading>
          <Text color="secondary" size="sm">
            Shioaji 即時報價、五檔、盤中零股、即時 1 分 K、自算指數與全市場異動掃描訊號（0 bytes 流量消耗，上限 200 主題）
          </Text>
        </VStack>
        <HStack gap={2} align="center">
          <StatusDot
            variant={connected ? 'success' : 'neutral'}
            label={connected ? '串流連線中' : '未連線'}
            isPulsing={connected}
          />
          <Text size="sm" weight="medium">
            {connected ? `串流中（${activeSubCount} / 200 主題）` : '已停止串流'}
          </Text>
        </HStack>
      </HStack>

      <Banner
        status="info"
        title="零查詢流量與自動斷線清理"
        description="即時訂閱完全不消耗每日 500MB 查詢流量額度；切換離開本頁籤或關閉視窗時會自動關閉 SSE 並通知後端取消訂閱。"
      />

      {error ? <Banner status="error" title="串流錯誤" description={error} /> : null}
      {streamWarning ? (
        <Banner status="warning" title="串流狀態提醒" description={streamWarning} />
      ) : null}

      <Card padding={4}>
        <VStack gap={3}>
          <HStack gap={3} wrap="wrap" align="end">
            <TextInput
              label="訂閱標的代碼（逗號分隔）"
              size="sm"
              placeholder="例如：2330, 2317, 0050, AAPL"
              value={symbolsText}
              onChange={setSymbolsText}
              width={320}
            />
            <Button
              label={connected ? '更新訂閱' : '開始即時串流'}
              size="sm"
              variant="primary"
              isLoading={submitting}
              onClick={() => void handleStartStream()}
            />
            <Button
              label="停止並取消全部訂閱"
              size="sm"
              variant="destructive"
              isDisabled={!connected && activeSubCount === 0}
              onClick={() => void cleanupStream(true)}
            />
            <Button
              label="清空畫面紀錄"
              size="sm"
              variant="ghost"
              onClick={() => {
                setEvents([]);
                setQuotesMap({});
                setBooksMap({});
              }}
            />
          </HStack>

          <HStack gap={4} wrap="wrap">
            <CheckboxInput label="逐筆成交 (Tick)" value={subTicks} onChange={setSubTicks} />
            <CheckboxInput label="五檔委買賣 (BidAsk)" value={subBidAsk} onChange={setSubBidAsk} />
            <CheckboxInput label="盤中零股 (Odd Lot)" value={subOddLot} onChange={setSubOddLot} />
            <CheckboxInput label="即時 1 分 K (KBar)" value={subKbar} onChange={setSubKbar} />
            <CheckboxInput
              label="大盤自算指數與產業貢獻"
              value={subIndex}
              onChange={setSubIndex}
            />
            <CheckboxInput
              label="全市場異動掃描訊號 (漲跌停／急拉／爆量)"
              value={subScanner}
              onChange={setSubScanner}
            />
          </HStack>
        </VStack>
      </Card>

      <Grid columns={{ minWidth: 380, max: 2 }} gap={4}>
        <Card padding={4}>
          <VStack gap={3}>
            <Heading level={4}>即時報價看板 ({quoteRows.length})</Heading>
            <Table
              data={quoteRows}
              columns={quoteColumns}
              idKey="code"
              density="compact"
              hasHover
              emptyState={
                <EmptyState
                  title="等待即時報價推播"
                  description="點擊「開始即時串流」後，盤中成交與試撮報價將即時更新於此。"
                  isCompact
                />
              }
            />
          </VStack>
        </Card>

        <Card padding={4}>
          <VStack gap={3}>
            <Heading level={4}>五檔委買委賣報價梯 ({bookList.length})</Heading>
            {bookList.length > 0 ? (
              <VStack gap={3}>
                {bookList.slice(0, 3).map((book) => (
                  <Card key={book.code} padding={3} variant="muted">
                    <VStack gap={2}>
                      <HStack justify="between">
                        <Text weight="bold">{book.code}</Text>
                        <Text color="secondary" size="xsm" hasTabularNumbers>
                          {book.time}
                        </Text>
                      </HStack>
                      <Grid columns={2} gap={2}>
                        <VStack gap={1}>
                          <Text size="xsm" color="secondary">
                            委買五檔（買量 / 買價）
                          </Text>
                          {book.bidPrices.slice(0, 5).map((p, idx) => (
                            <HStack key={`b-${idx}`} justify="between">
                              <Text size="sm" hasTabularNumbers>
                                {formatNumber(book.bidVolumes[idx])}
                              </Text>
                              <PnlValue value={p} mode="number" decimals={2} signed={false} size="sm" />
                            </HStack>
                          ))}
                        </VStack>
                        <VStack gap={1}>
                          <Text size="xsm" color="secondary">
                            委賣五檔（賣價 / 賣量）
                          </Text>
                          {book.askPrices.slice(0, 5).map((p, idx) => (
                            <HStack key={`a-${idx}`} justify="between">
                              <Text size="sm" weight="semibold" hasTabularNumbers>
                                {formatPrice(p)}
                              </Text>
                              <Text size="sm" hasTabularNumbers>
                                {formatNumber(book.askVolumes[idx])}
                              </Text>
                            </HStack>
                          ))}
                        </VStack>
                      </Grid>
                    </VStack>
                  </Card>
                ))}
              </VStack>
            ) : (
              <EmptyState
                title="等待五檔委買委賣推播"
                description="勾選「五檔委買賣 (BidAsk)」並啟動串流。"
                isCompact
              />
            )}
          </VStack>
        </Card>
      </Grid>

      <Card padding={4}>
        <VStack gap={3}>
          <HStack justify="between" align="center">
            <Heading level={4}>即時事件與掃描訊號流（最近 {events.length} 筆）</Heading>
            <Text color="secondary" size="xsm">
              包含盤中零股、即時 1m KBar、大盤產業貢獻與全市場異動訊號
            </Text>
          </HStack>
          <Table
            data={events}
            columns={eventColumns}
            idKey="id"
            density="compact"
            hasHover
            isStriped
            emptyState={
              <EmptyState title="尚無即時串流事件" description="啟動串流後將即時顯示事件。" isCompact />
            }
          />
        </VStack>
      </Card>
    </VStack>
  );
}
