import { useCallback, useEffect, useMemo, useState } from 'react';
import type { EChartsOption } from 'echarts';
import { Badge } from '@astryxdesign/core/Badge';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { Card } from '@astryxdesign/core/Card';
import { EmptyState } from '@astryxdesign/core/EmptyState';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { Selector } from '@astryxdesign/core/Selector';
import { Table } from '@astryxdesign/core/Table';
import { Tab, TabList } from '@astryxdesign/core/TabList';
import { Text } from '@astryxdesign/core/Text';
import { TextInput } from '@astryxdesign/core/TextInput';
import { VStack } from '@astryxdesign/core/VStack';
import { EChartBox } from '../components/EChartBox';
import { PnlBadge, PnlValue } from '../components/PnlDisplay';
import type { DahowApiClient } from '../lib/api';
import { formatNumber, formatPrice } from '../lib/format';
import type { ChartPalette } from '../lib/themeColors';
import type {
  CreditRefreshRow,
  IndexComponentRow,
  IndexComponentsResponse,
  IndexIndustryGroup,
  NoticeRow,
  PunishRow,
  RiskRadarRow,
} from '../lib/types';

interface RiskChipTabProps {
  api: DahowApiClient;
  refreshNonce: number;
  themeKey: string;
  onSelectSymbol: (code: string, region?: string) => void;
}

export function RiskChipTab({
  api,
  refreshNonce,
  themeKey,
  onSelectSymbol,
}: RiskChipTabProps) {
  const [subTab, setSubTab] = useState<string>('radar');

  const [radar, setRadar] = useState<RiskRadarRow[]>([]);
  const [punishList, setPunishList] = useState<PunishRow[]>([]);
  const [noticeList, setNoticeList] = useState<NoticeRow[]>([]);
  const [creditCodes, setCreditCodes] = useState<string>('2330,2317,2454,0050');
  const [creditRows, setCreditRows] = useState<CreditRefreshRow[]>([]);

  const [indexCode, setIndexCode] = useState<string>('IX0001');
  const [indexData, setIndexData] = useState<IndexComponentsResponse | null>(null);

  const [loading, setLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [creditNotice, setCreditNotice] = useState<string | null>(null);

  const loadRadar = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const rows = await api.getRiskRadar();
      setRadar(Array.isArray(rows) ? rows : []);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入風險雷達');
    } finally {
      setLoading(false);
    }
  }, [api]);

  const loadCachedCredit = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const rows = await api.getCredit();
      setCreditRows(Array.isArray(rows) ? rows : []);
    } catch (err) {
      setError(err instanceof Error ? err.message : '無法載入已快取資券餘額');
    } finally {
      setLoading(false);
    }
  }, [api]);

  const loadRegulatory = useCallback(
    async (refresh = false) => {
      setLoading(true);
      setError(null);
      try {
        const [pRows, nRows] = await Promise.all([
          api.getPunish(refresh),
          api.getNotice(refresh),
        ]);
        setPunishList(Array.isArray(pRows) ? pRows : []);
        setNoticeList(Array.isArray(nRows) ? nRows : []);
      } catch (err) {
        setError(err instanceof Error ? err.message : '無法載入處置／注意股名單');
      } finally {
        setLoading(false);
      }
    },
    [api],
  );

  const loadIndexComponents = useCallback(
    async (refresh = false) => {
      setLoading(true);
      setError(null);
      try {
        const res = await api.getIndexComponents(indexCode, refresh);
        setIndexData(res);
      } catch (err) {
        setError(err instanceof Error ? err.message : '無法載入大盤產業與成分股資料');
      } finally {
        setLoading(false);
      }
    },
    [api, indexCode],
  );

  useEffect(() => {
    if (subTab === 'radar') {
      void loadRadar();
    } else if (subTab === 'credit') {
      void loadCachedCredit();
    } else if (subTab === 'punish' || subTab === 'notice') {
      void loadRegulatory(false);
    } else if (subTab === 'index') {
      void loadIndexComponents(false);
    }
  }, [subTab, loadRadar, loadCachedCredit, loadRegulatory, loadIndexComponents, refreshNonce]);

  const handleRefreshCredit = async () => {
    const codes = creditCodes
      .split(/[\s,]+/)
      .map((s) => s.trim().toUpperCase())
      .filter(Boolean);
    if (codes.length === 0) return;
    setLoading(true);
    setError(null);
    setCreditNotice(null);
    try {
      const res = await api.refreshCredit(codes);
      setCreditRows(Array.isArray(res.items) ? res.items : []);
      setCreditNotice(
        res.offline
          ? `目前為離線模式，顯示 ${res.items.length} 檔已快取之資券餘額。`
          : `已更新 ${res.credit_count} 檔資券餘額與 ${res.short_source_count} 檔或有券源。`,
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : '資券餘額查詢失敗');
    } finally {
      setLoading(false);
    }
  };

  const industryChartOption = useCallback(
    (palette: ChartPalette): EChartsOption => {
      const groups = [...(indexData?.industries || [])].sort((a, b) => a.points - b.points);
      return {
        tooltip: { trigger: 'axis', axisPointer: { type: 'shadow' } },
        grid: { left: 16, right: 32, top: 16, bottom: 28, containLabel: true },
        xAxis: {
          type: 'value',
          name: '貢獻點數',
          nameTextStyle: { color: palette.textSecondary },
          axisLabel: { color: palette.textSecondary },
          splitLine: { lineStyle: { color: palette.border } },
        },
        yAxis: {
          type: 'category',
          data: groups.map((g) => g.name || g.category),
          axisLabel: { color: palette.textSecondary },
          axisLine: { lineStyle: { color: palette.border } },
        },
        series: [
          {
            name: '點數貢獻',
            type: 'bar',
            data: groups.map((g) => ({
              value: Number((g.points || 0).toFixed(2)),
              itemStyle: {
                color: (g.points || 0) >= 0 ? palette.gain : palette.loss,
              },
            })),
          },
        ],
      };
    },
    [indexData],
  );

  const radarColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (r: RiskRadarRow) => (
          <Button
            label={`${r.code} ${r.name || ''}`.trim()}
            size="sm"
            variant="ghost"
            onClick={() => onSelectSymbol(r.code, 'TW')}
          />
        ),
      },
      {
        key: 'sources',
        header: '來源',
        renderCell: (r: RiskRadarRow) => <Badge variant="info" label={r.sources || '追蹤'} />,
      },
      {
        key: 'punish_status',
        header: '處置狀態',
        renderCell: (r: RiskRadarRow) => {
          const status = r.punish_status || r.punish;
          return status ? (
            <Badge variant="error" label={`${status} ${r.punish_end_date || ''}`.trim()} />
          ) : (
            <Text color="secondary">正常</Text>
          );
        },
      },
      {
        key: 'notice_status',
        header: '注意狀態',
        renderCell: (r: RiskRadarRow) => {
          const status = r.notice_status || r.notice;
          return status ? (
            <Badge variant="warning" label={status} />
          ) : (
            <Text color="secondary">正常</Text>
          );
        },
      },
      {
        key: 'margin_unit',
        header: '融資剩餘張',
        align: 'end' as const,
        renderCell: (r: RiskRadarRow) => <Text hasTabularNumbers>{formatNumber(r.margin_unit)}</Text>,
      },
      {
        key: 'short_unit',
        header: '融券剩餘張',
        align: 'end' as const,
        renderCell: (r: RiskRadarRow) => <Text hasTabularNumbers>{formatNumber(r.short_unit)}</Text>,
      },
      {
        key: 'short_stock_source',
        header: '融券配額／券源',
        align: 'end' as const,
        renderCell: (r: RiskRadarRow) => (
          <Text hasTabularNumbers>{formatNumber(r.short_stock_source)}</Text>
        ),
      },
    ],
    [onSelectSymbol],
  );

  const punishColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (r: PunishRow) => (
          <HStack gap={1.5} align="center">
            <Button
              label={`${r.code} ${r.name || ''}`.trim()}
              size="sm"
              variant="ghost"
              onClick={() => onSelectSymbol(r.code, 'TW')}
            />
            {r.is_held ? <Badge variant="error" label="持股" /> : null}
            {r.is_watched ? <Badge variant="warning" label="自選" /> : null}
          </HStack>
        ),
      },
      { key: 'start_date', header: '起日' },
      { key: 'end_date', header: '迄日' },
      {
        key: 'interval',
        header: '撮合間隔',
        renderCell: (r: PunishRow) => <Badge variant="error" label={r.interval || '—'} />,
      },
      {
        key: 'unit_limit',
        header: '單筆／單日上限',
        align: 'end' as const,
        renderCell: (r: PunishRow) => (
          <Text hasTabularNumbers>
            {formatNumber(r.unit_limit)} / {formatNumber(r.total_limit)}
          </Text>
        ),
      },
      { key: 'description', header: '處置說明' },
    ],
    [onSelectSymbol],
  );

  const noticeColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (r: NoticeRow) => (
          <HStack gap={1.5} align="center">
            <Button
              label={`${r.code} ${r.name || ''}`.trim()}
              size="sm"
              variant="ghost"
              onClick={() => onSelectSymbol(r.code, 'TW')}
            />
            {r.is_held ? <Badge variant="error" label="持股" /> : null}
            {r.is_watched ? <Badge variant="warning" label="自選" /> : null}
          </HStack>
        ),
      },
      { key: 'announced_date', header: '公告日' },
      {
        key: 'close',
        header: '收盤價',
        align: 'end' as const,
        renderCell: (r: NoticeRow) => <Text hasTabularNumbers>{formatPrice(r.close)}</Text>,
      },
      { key: 'reason', header: '注意原因' },
    ],
    [onSelectSymbol],
  );

  const creditColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '標的',
        renderCell: (r: CreditRefreshRow) => (
          <Button
            label={`${r.code} ${r.name || ''}`.trim()}
            size="sm"
            variant="ghost"
            onClick={() => onSelectSymbol(r.code, 'TW')}
          />
        ),
      },
      {
        key: 'margin_unit',
        header: '融資剩餘張',
        align: 'end' as const,
        renderCell: (r: CreditRefreshRow) => (
          <Text hasTabularNumbers>{formatNumber(r.margin_unit)}</Text>
        ),
      },
      {
        key: 'margin_loan_ratio',
        header: '融資成數%',
        align: 'end' as const,
        renderCell: (r: CreditRefreshRow) => (
          <Text hasTabularNumbers>{r.margin_loan_ratio ?? '—'}%</Text>
        ),
      },
      {
        key: 'short_unit',
        header: '融券剩餘張',
        align: 'end' as const,
        renderCell: (r: CreditRefreshRow) => (
          <Text hasTabularNumbers>{formatNumber(r.short_unit)}</Text>
        ),
      },
      {
        key: 'short_margin_ratio',
        header: '融券保證金成數%',
        align: 'end' as const,
        renderCell: (r: CreditRefreshRow) => (
          <Text hasTabularNumbers>{r.short_margin_ratio ?? '—'}%</Text>
        ),
      },
      {
        key: 'short_stock_source',
        header: '或有券源 (張)',
        align: 'end' as const,
        renderCell: (r: CreditRefreshRow) => (
          <Text weight="semibold" hasTabularNumbers>
            {formatNumber(r.short_stock_source)}
          </Text>
        ),
      },
      { key: 'update_time', header: '更新時間' },
    ],
    [onSelectSymbol],
  );

  const industryColumns = useMemo(
    () => [
      { key: 'name', header: '產業名稱' },
      {
        key: 'item_count',
        header: '家數',
        align: 'end' as const,
        renderCell: (g: IndexIndustryGroup) => <Text hasTabularNumbers>{g.item_count}</Text>,
      },
      {
        key: 'weighted_pct_chg',
        header: '加權漲跌幅',
        align: 'end' as const,
        renderCell: (g: IndexIndustryGroup) => <PnlBadge value={g.weighted_pct_chg} mode="pct" />,
      },
      {
        key: 'points',
        header: '貢獻點數',
        align: 'end' as const,
        renderCell: (g: IndexIndustryGroup) => (
          <PnlValue value={g.points} mode="number" decimals={2} />
        ),
      },
      {
        key: 'reference_weight_ppm',
        header: '權重%',
        align: 'end' as const,
        renderCell: (g: IndexIndustryGroup) => (
          <Text hasTabularNumbers>{((g.reference_weight_ppm ?? 0) / 10000).toFixed(2)}%</Text>
        ),
      },
      {
        key: 'amount_share_bps',
        header: '成交占比%',
        align: 'end' as const,
        renderCell: (g: IndexIndustryGroup) => (
          <Text hasTabularNumbers>{((g.amount_share_bps ?? 0) / 100).toFixed(2)}%</Text>
        ),
      },
      {
        key: 'breadth',
        header: '漲／跌／平',
        align: 'end' as const,
        renderCell: (g: IndexIndustryGroup) => (
          <Text hasTabularNumbers>
            {g.advance_count} / {g.decline_count} / {g.unchanged_count}
          </Text>
        ),
      },
    ],
    [],
  );

  const componentColumns = useMemo(
    () => [
      {
        key: 'code',
        header: '成分股',
        renderCell: (c: IndexComponentRow) => (
          <Button
            label={`${c.code} ${c.name || ''}`.trim()}
            size="sm"
            variant="ghost"
            onClick={() => onSelectSymbol(c.code, 'TW')}
          />
        ),
      },
      { key: 'category', header: '產業' },
      {
        key: 'price',
        header: '成交價',
        align: 'end' as const,
        renderCell: (c: IndexComponentRow) => <Text hasTabularNumbers>{formatPrice(c.price)}</Text>,
      },
      {
        key: 'pct_chg',
        header: '漲跌幅',
        align: 'end' as const,
        renderCell: (c: IndexComponentRow) => <PnlBadge value={c.pct_chg} mode="pct" />,
      },
      {
        key: 'points',
        header: '貢獻點數',
        align: 'end' as const,
        renderCell: (c: IndexComponentRow) => (
          <PnlValue value={c.points} mode="number" decimals={2} />
        ),
      },
      {
        key: 'reference_weight_ppm',
        header: '權重%',
        align: 'end' as const,
        renderCell: (c: IndexComponentRow) => (
          <Text hasTabularNumbers>{((c.reference_weight_ppm ?? 0) / 10000).toFixed(2)}%</Text>
        ),
      },
      {
        key: 'total_amount',
        header: '成交額(億)',
        align: 'end' as const,
        renderCell: (c: IndexComponentRow) => (
          <Text hasTabularNumbers>{((c.total_amount ?? 0) / 1e8).toFixed(2)}</Text>
        ),
      },
    ],
    [onSelectSymbol],
  );

  return (
    <VStack gap={5}>
      <VStack gap={1}>
        <Heading level={2}>籌碼、監理風控與大盤 32 產業結構</Heading>
        <Text color="secondary" size="sm">
          資券餘額 (credit_enquires)、融券配額 (short_stock_sources)、現行處置股 (punish)、注意股 (notice) 與 IX0001／IX0043 成分股及 32 產業權重
        </Text>
      </VStack>

      {error ? <Banner status="error" title="查詢失敗" description={error} /> : null}

      <TabList value={subTab} onChange={setSubTab} hasDivider>
        <Tab value="radar" label="持股／自選風險雷達" />
        <Tab value="credit" label="資券餘額與融券配額" />
        <Tab value="punish" label={`處置股 (${punishList.length})`} />
        <Tab value="notice" label={`注意股 (${noticeList.length})`} />
        <Tab value="index" label="大盤成分股與 32 產業" />
      </TabList>

      {subTab === 'radar' ? (
        <VStack gap={3}>
          <HStack justify="end">
            <Button
              label="重新檢查風險雷達"
              size="sm"
              variant="primary"
              isLoading={loading}
              onClick={() => void loadRadar()}
            />
          </HStack>
          <Table
            data={radar}
            columns={radarColumns}
            idKey="code"
            density="compact"
            hasHover
            isStriped
            emptyState={
              <EmptyState
                title="尚無追蹤風險紀錄"
                description="請同步持股、自選股與處置／注意股名單。"
                isCompact
              />
            }
          />
        </VStack>
      ) : null}

      {subTab === 'credit' ? (
        <VStack gap={4}>
          <Card padding={4}>
            <HStack gap={2} wrap="wrap" align="end">
              <TextInput
                label="查詢代碼清單（逗號或空白分隔）"
                size="sm"
                placeholder="例如：2330, 2317, 2454, 0050"
                value={creditCodes}
                onChange={setCreditCodes}
                width={320}
              />
              <Button
                label="批次查詢資券與券源"
                size="sm"
                variant="primary"
                isLoading={loading}
                onClick={() => void handleRefreshCredit()}
              />
            </HStack>
          </Card>
          {creditNotice ? (
            <Banner status="info" title="資券查詢狀態" description={creditNotice} />
          ) : null}
          <Table
            data={creditRows}
            columns={creditColumns}
            idKey="code"
            density="compact"
            hasHover
            isStriped
            emptyState={
              <EmptyState
                title="輸入代碼以查詢資券餘額與融券配額"
                description="透過 Shioaji credit_enquires 與 short_stock_sources 批次查詢並寫入快取。"
                isCompact
              />
            }
          />
        </VStack>
      ) : null}

      {subTab === 'punish' ? (
        <VStack gap={3}>
          <HStack justify="end" gap={2}>
            <Button
              label="從 Shioaji 更新處置／注意名單"
              size="sm"
              variant="primary"
              isLoading={loading}
              onClick={() => void loadRegulatory(true)}
            />
          </HStack>
          <Table
            data={punishList}
            columns={punishColumns}
            idKey={(r) => `${r.code}-${r.start_date}-${r.end_date}`}
            density="compact"
            hasHover
            isStriped
            emptyState={<EmptyState title="目前無處置股紀錄" isCompact />}
          />
        </VStack>
      ) : null}

      {subTab === 'notice' ? (
        <VStack gap={3}>
          <HStack justify="end" gap={2}>
            <Button
              label="從 Shioaji 更新處置／注意名單"
              size="sm"
              variant="primary"
              isLoading={loading}
              onClick={() => void loadRegulatory(true)}
            />
          </HStack>
          <Table
            data={noticeList}
            columns={noticeColumns}
            idKey={(r) => `${r.code}-${r.announced_date}`}
            density="compact"
            hasHover
            isStriped
            emptyState={<EmptyState title="目前無注意股紀錄" isCompact />}
          />
        </VStack>
      ) : null}

      {subTab === 'index' ? (
        <VStack gap={4}>
          <Card padding={4}>
            <HStack gap={3} wrap="wrap" align="end" justify="between">
              <HStack gap={2} align="end">
                <Selector
                  label="大盤指數"
                  size="sm"
                  value={indexCode}
                  onChange={(v) => setIndexCode(v || 'IX0001')}
                  options={[
                    { value: 'IX0001', label: 'IX0001 加權指數 (TSE)' },
                    { value: 'IX0043', label: 'IX0043 櫃買指數 (OTC)' },
                  ]}
                  width={220}
                />
                <Button
                  label="從 Shioaji 更新指數結構"
                  size="sm"
                  variant="primary"
                  isLoading={loading}
                  onClick={() => void loadIndexComponents(true)}
                />
              </HStack>
              {indexData?.calculated_at ? (
                <Text color="secondary" size="xsm">
                  計算時間：{indexData.calculated_at}
                </Text>
              ) : null}
            </HStack>
          </Card>

          {indexData?.industries && indexData.industries.length > 0 ? (
            <Card padding={4}>
              <VStack gap={3}>
                <Heading level={4}>{indexCode} 產業點數貢獻排行</Heading>
                <EChartBox buildOption={industryChartOption} height={480} themeKey={themeKey} />
              </VStack>
            </Card>
          ) : null}

          <VStack gap={2}>
            <Heading level={4}>
              32 產業類股權重與廣度 ({indexData?.industries?.length ?? 0})
            </Heading>
            <Table
              data={indexData?.industries || []}
              columns={industryColumns}
              idKey="category"
              density="compact"
              hasHover
              isStriped
              emptyState={<EmptyState title="尚無產業結構快取" isCompact />}
            />
          </VStack>

          <VStack gap={2}>
            <Heading level={4}>
              前 50 大權值貢獻成分股 ({indexData?.top_contributors?.length ?? 0})
            </Heading>
            <Table
              data={(indexData?.top_contributors || indexData?.components || []).slice(0, 50)}
              columns={componentColumns}
              idKey="code"
              density="compact"
              hasHover
              isStriped
              emptyState={<EmptyState title="尚無成分股快取" isCompact />}
            />
          </VStack>
        </VStack>
      ) : null}
    </VStack>
  );
}
