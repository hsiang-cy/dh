import { useCallback, useEffect, useMemo, useState } from 'react';
import { Badge } from '@astryxdesign/core/Badge';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { Card } from '@astryxdesign/core/Card';
import { EmptyState } from '@astryxdesign/core/EmptyState';
import { Grid } from '@astryxdesign/core/Grid';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { Selector } from '@astryxdesign/core/Selector';
import { Table } from '@astryxdesign/core/Table';
import { Text } from '@astryxdesign/core/Text';
import { TextArea } from '@astryxdesign/core/TextArea';
import { VStack } from '@astryxdesign/core/VStack';
import type { DahowApiClient } from '../lib/api';
import { buildCsvContent } from '../lib/format';
import { saveCsvFile } from '../lib/platform';
import type { SqlPreset, SqlQueryResponse, SqlSchemaObject } from '../lib/types';

interface SqlWorkbenchTabProps {
  api: DahowApiClient;
}

function getPresetLabel(p: SqlPreset): string {
  return p.title || p.name || p.id;
}

function normalizeSchemaObjects(
  items: Array<SqlSchemaObject | string> | undefined,
): SqlSchemaObject[] {
  if (!Array.isArray(items)) return [];
  const result: SqlSchemaObject[] = [];
  for (const item of items) {
    if (typeof item === 'string') {
      result.push({ name: item, columns: [] });
    } else if (item && typeof item === 'object' && typeof item.name === 'string') {
      result.push({
        name: item.name,
        columns: Array.isArray(item.columns) ? item.columns : [],
      });
    }
  }
  return result;
}

// 10 built-in DuckDB 2.0+ read-only presets (strictly NO win-rate column anywhere)
const FALLBACK_PRESETS: SqlPreset[] = [
  {
    id: 'monthly_pnl',
    title: '1. 月度已實現損益、報酬率與累計走勢',
    sql: `SELECT
    strftime(CAST(date AS DATE), '%Y-%m') AS 月份,
    COUNT(*) AS 筆數,
    SUM(quantity) AS 總股數,
    ROUND(SUM(buy_cost), 0) AS 投入成本,
    ROUND(SUM(sell_amount), 0) AS 賣出金額,
    ROUND(SUM(pnl), 0) AS 已實現損益,
    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 月報酬率百分比,
    ROUND(SUM(total_fee + total_tax), 0) AS 稅費合計,
    ROUND(SUM(SUM(pnl)) OVER (ORDER BY strftime(CAST(date AS DATE), '%Y-%m')), 0) AS 累計損益
FROM v_realized_trades
GROUP BY 1
ORDER BY 1 DESC;`,
  },
  {
    id: 'by_symbol',
    title: '2. 各標的已實現損益、報酬率與持有天數排行',
    sql: `SELECT
    code AS 代碼,
    name AS 名稱,
    COUNT(*) AS 次數,
    SUM(quantity) AS 總股數,
    ROUND(SUM(buy_cost), 0) AS 投入成本,
    ROUND(SUM(pnl), 0) AS 已實現損益,
    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 報酬率百分比,
    ROUND(AVG(holding_days), 1) AS 平均持有天數,
    ROUND(SUM(total_fee + total_tax), 0) AS 稅費合計
FROM v_realized_trades
GROUP BY code, name
ORDER BY 已實現損益 DESC;`,
  },
  {
    id: 'holding_buckets',
    title: '3. 持有天數區間損益與報酬分布',
    sql: `SELECT
    CASE
        WHEN holding_days IS NULL THEN '未載入明細'
        WHEN holding_days <= 7 THEN '0~7 天（短線）'
        WHEN holding_days <= 30 THEN '8~30 天（月內）'
        WHEN holding_days <= 90 THEN '31~90 天（季內）'
        WHEN holding_days <= 180 THEN '91~180 天（半年）'
        ELSE '180 天以上（長抱）'
    END AS 持有區間,
    COUNT(*) AS 筆數,
    ROUND(SUM(buy_cost), 0) AS 投入成本,
    ROUND(SUM(pnl), 0) AS 總損益,
    ROUND(100.0 * SUM(pnl) / NULLIF(SUM(buy_cost), 0), 2) AS 區間報酬率百分比,
    ROUND(AVG(pnl), 0) AS 平均單筆損益
FROM v_realized_trades
GROUP BY 1
ORDER BY 總損益 DESC;`,
  },
  {
    id: 'dca_vs_lot',
    title: '4. 目前持股：零股／定期定額 vs 整張成本比較',
    sql: `SELECT
    pd.code AS 代碼,
    COALESCE(c.name, pd.code) AS 名稱,
    CASE WHEN pd.quantity < 1000 THEN '零股/定期定額' ELSE '整張' END AS 買入類型,
    COUNT(*) AS 買入次數,
    SUM(pd.quantity) AS 總股數,
    ROUND(SUM(pd.cost), 0) AS 總成本,
    ROUND(SUM(pd.cost) / NULLIF(SUM(pd.quantity), 0), 2) AS 平均成本,
    ROUND(SUM(pd.pnl), 0) AS 未實現損益,
    ROUND(SUM(pd.ex_dividends), 0) AS 累計除息,
    ROUND(SUM(pd.pnl + pd.ex_dividends), 0) AS 含息損益,
    ROUND(100.0 * SUM(pd.pnl + pd.ex_dividends) / NULLIF(SUM(pd.cost), 0), 2) AS 含息報酬率百分比
FROM position_details pd
LEFT JOIN contracts c ON c.code = pd.code
GROUP BY 1, 2, 3
ORDER BY pd.code, 買入類型;`,
  },
  {
    id: 'buy_calendar',
    title: '5. 目前持股：各月投入資金分布',
    sql: `SELECT
    strftime(CAST(buy_date AS DATE), '%Y-%m') AS 買入月份,
    COUNT(*) AS 買入筆數,
    COUNT(DISTINCT code) AS 標的數,
    ROUND(SUM(cost), 0) AS 投入金額,
    ROUND(SUM(fee), 0) AS 手續費,
    ROUND(SUM(pnl), 0) AS 該批未實現損益
FROM position_details
GROUP BY 1
ORDER BY 1 DESC;`,
  },
  {
    id: 'portfolio_risk_radar',
    title: '6. 持股與自選股監理／籌碼風險雷達',
    sql: `SELECT * FROM v_portfolio_risk_radar;`,
  },
  {
    id: 'industry_structure',
    title: '7. 加權指數 32 產業點數貢獻與強弱廣度',
    sql: `SELECT
    category AS 產業代碼,
    name AS 產業名稱,
    item_count AS 家數,
    ROUND(weighted_pct_chg, 2) AS 加權漲跌幅百分比,
    ROUND(equal_weight_pct_chg, 2) AS 等權漲跌幅百分比,
    ROUND(points, 2) AS 貢獻點數,
    ROUND(reference_weight_ppm / 10000.0, 2) AS 權重百分比,
    ROUND(amount_share_bps / 100.0, 2) AS 成交占比百分比,
    advance_count AS 上漲,
    decline_count AS 下跌
FROM index_industry_groups
WHERE index_code = 'IX0001'
ORDER BY points DESC;`,
  },
  {
    id: 'kbar_15m_vwap',
    title: '8. 1 分 K 棒即時重採樣（15 分 K + 均價）',
    sql: `SELECT
    code AS 代碼,
    strftime(
        time_bucket(INTERVAL '15 minutes', TIMESTAMP '1970-01-01' + to_microseconds(CAST(ts // 1000 AS BIGINT))),
        '%Y-%m-%d %H:%M'
    ) AS 時間區間,
    arg_min(open, ts) AS 開盤,
    MAX(high) AS 最高,
    MIN(low) AS 最低,
    arg_max(close, ts) AS 收盤,
    SUM(volume) AS 成交量,
    ROUND(SUM(amount) / NULLIF(SUM(volume) * 1000.0, 0), 2) AS 區間均價估算
FROM kbars
WHERE region = 'TW'
GROUP BY 1, 2
ORDER BY 1, 2 DESC
LIMIT 200;`,
  },
  {
    id: 'market_top_turnover',
    title: '9. 全市場日行情高成交額與振幅篩選',
    sql: `WITH latest AS (SELECT MAX(trade_date) AS d FROM daily_quotes)
SELECT
    dq.trade_date AS 日期,
    dq.code AS 代碼,
    COALESCE(c.name, dq.code) AS 名稱,
    dq.open AS 開盤,
    dq.high AS 最高,
    dq.low AS 最低,
    dq.close AS 收盤,
    ROUND(100.0 * (dq.high - dq.low) / NULLIF(dq.open, 0), 2) AS 日內振幅百分比,
    dq.volume AS 成交量張,
    ROUND(dq.amount / 1e8, 2) AS 成交額億
FROM daily_quotes dq
JOIN latest l ON l.d = dq.trade_date
LEFT JOIN contracts c ON c.code = dq.code
ORDER BY dq.amount DESC
LIMIT 50;`,
  },
  {
    id: 'net_worth_history',
    title: '10. 資產淨值與現金／持股配置走勢',
    sql: `SELECT
    snapshot_date AS 日期,
    ROUND(COALESCE(acc_balance, 0), 0) AS 銀行餘額,
    ROUND(COALESCE(total_cost, 0), 0) AS 持股成本,
    ROUND(COALESCE(total_market_value, 0), 0) AS 持股市值,
    ROUND(COALESCE(total_unrealized_pnl, 0), 0) AS 未實現損益,
    ROUND(COALESCE(total_ex_dividends, 0), 0) AS 累計除息,
    ROUND(COALESCE(acc_balance, 0) + COALESCE(total_market_value, 0), 0) AS 總資產估算
FROM account_snapshots
ORDER BY snapshot_date DESC;`,
  },
];

const FALLBACK_VIEWS: SqlSchemaObject[] = [
  { name: 'v_realized_trades', columns: [] },
  { name: 'v_positions_enriched', columns: [] },
  { name: 'v_portfolio_risk_radar', columns: [] },
  { name: 'v_daily_market_breadth', columns: [] },
];

export function SqlWorkbenchTab({ api }: SqlWorkbenchTabProps) {
  const [presets, setPresets] = useState<SqlPreset[]>(FALLBACK_PRESETS);
  const [tables, setTables] = useState<SqlSchemaObject[]>([]);
  const [views, setViews] = useState<SqlSchemaObject[]>(FALLBACK_VIEWS);
  const [duckdbVersion, setDuckdbVersion] = useState<string>('');
  const [selectedPresetId, setSelectedPresetId] = useState<string>(FALLBACK_PRESETS[0].id);
  const [sql, setSql] = useState<string>(FALLBACK_PRESETS[0].sql);
  const [limit, setLimit] = useState<string>('500');

  const [result, setResult] = useState<SqlQueryResponse | null>(null);
  const [running, setRunning] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [exportMsg, setExportMsg] = useState<string | null>(null);

  useEffect(() => {
    void api
      .getSqlPresets()
      .then((res) => {
        if (res.duckdb_version) {
          setDuckdbVersion(res.duckdb_version);
        }
        if (Array.isArray(res.presets) && res.presets.length > 0) {
          setPresets(res.presets);
          setSelectedPresetId(res.presets[0].id);
          setSql(res.presets[0].sql);
        }
        const normTables = normalizeSchemaObjects(res.tables);
        if (normTables.length > 0) {
          setTables(normTables);
        }
        const normViews = normalizeSchemaObjects(res.views);
        if (normViews.length > 0) {
          setViews(normViews);
        }
      })
      .catch(() => {
        // Keep built-in offline presets
      });
  }, [api]);

  const handleApplyPreset = (presetId: string | null) => {
    if (!presetId) return;
    setSelectedPresetId(presetId);
    const found = presets.find((p) => p.id === presetId);
    if (found) {
      setSql(found.sql);
    }
  };

  const handleRunQuery = useCallback(async () => {
    const trimmed = sql.trim();
    if (!trimmed) return;
    setRunning(true);
    setError(null);
    setExportMsg(null);
    try {
      const res = await api.runSqlQuery(trimmed, Number(limit) || 500);
      setResult(res);
    } catch (err) {
      setError(err instanceof Error ? err.message : '執行 SQL 查詢失敗');
    } finally {
      setRunning(false);
    }
  }, [api, sql, limit]);

  const normalizedRows = useMemo(() => {
    if (!result) return [];
    const cols = result.columns || [];
    return (result.rows || []).map((row, idx) => {
      const record: Record<string, unknown> = { __row_idx: idx };
      if (Array.isArray(row)) {
        cols.forEach((col, cIdx) => {
          record[col] = row[cIdx];
        });
      } else if (row && typeof row === 'object') {
        for (const col of cols) {
          record[col] = (row as Record<string, unknown>)[col];
        }
      }
      return record;
    });
  }, [result]);

  const tableColumns = useMemo(() => {
    if (!result?.columns) return [];
    return result.columns.map((col) => ({
      key: col,
      header: col,
      renderCell: (row: Record<string, unknown>) => {
        const val = row[col];
        if (val === null || val === undefined) {
          return <Text color="secondary">NULL</Text>;
        }
        if (typeof val === 'number') {
          return (
            <Text hasTabularNumbers>
              {Number.isInteger(val) ? val.toLocaleString('zh-TW') : val.toLocaleString('zh-TW', { maximumFractionDigits: 4 })}
            </Text>
          );
        }
        return <Text>{String(val)}</Text>;
      },
    }));
  }, [result]);

  const handleExportCsv = async () => {
    if (!result || !result.columns.length) return;
    const csv = buildCsvContent(
      result.columns,
      normalizedRows.map((row) => result.columns.map((c) => row[c] ?? '')),
    );
    const msg = await saveCsvFile(
      `dahow_sql_${selectedPresetId}_${new Date().toISOString().slice(0, 10)}.csv`,
      csv,
    );
    setExportMsg(msg);
  };

  return (
    <VStack gap={5}>
      <HStack justify="between" align="end" wrap="wrap" gap={3}>
        <VStack gap={1}>
          <Heading level={2}>DuckDB 2.0+ 唯讀 SQL 工作台</Heading>
          <Text color="secondary" size="sm">
            透過 READ_ONLY SQLite Attach 進行高速分析查詢，內建 10 組預設查詢範本（封鎖所有寫入語法）
          </Text>
        </VStack>
        <Badge
          variant="info"
          label={duckdbVersion ? `DuckDB ${duckdbVersion} · READ_ONLY` : 'READ_ONLY 隔離模式'}
        />
      </HStack>

      <Grid columns={{ minWidth: 280, max: 3 }} gap={4}>
        <Card padding={4}>
          <VStack gap={3}>
            <Heading level={4}>10 組預設分析查詢</Heading>
            <VStack gap={1.5}>
              {presets.map((p, idx) => (
                <Button
                  key={p.id}
                  label={`${idx + 1}. ${getPresetLabel(p).replace(/^\d+\.\s*/, '')}`}
                  size="sm"
                  variant={selectedPresetId === p.id ? 'primary' : 'ghost'}
                  width="100%"
                  onClick={() => handleApplyPreset(p.id)}
                />
              ))}
            </VStack>

            <VStack gap={1.5}>
              <Text type="label" size="sm" color="secondary">
                分析視圖 (TEMP Views)
              </Text>
              <HStack gap={1} wrap="wrap">
                {views.map((v) => (
                  <Button
                    key={v.name}
                    label={v.columns.length > 0 ? `${v.name} (${v.columns.length})` : v.name}
                    size="sm"
                    variant="secondary"
                    onClick={() => setSql(`SELECT * FROM ${v.name} LIMIT 50;`)}
                  />
                ))}
              </HStack>
            </VStack>

            {tables.length > 0 ? (
              <VStack gap={1.5}>
                <Text type="label" size="sm" color="secondary">
                  SQLite 資料表 ({tables.length})
                </Text>
                <HStack gap={1} wrap="wrap">
                  {tables.map((t) => (
                    <Badge
                      key={t.name}
                      variant="neutral"
                      label={t.columns.length > 0 ? `${t.name} (${t.columns.length})` : t.name}
                    />
                  ))}
                </HStack>
              </VStack>
            ) : null}
          </VStack>
        </Card>

        <Card padding={4}>
          <VStack gap={3}>
            <HStack gap={2} wrap="wrap" align="end" justify="between">
              <Selector
                label="快速切換預設查詢"
                size="sm"
                value={selectedPresetId}
                onChange={handleApplyPreset}
                options={presets.map((p, idx) => ({
                  value: p.id,
                  label: `${idx + 1}. ${getPresetLabel(p).replace(/^\d+\.\s*/, '')}`,
                }))}
                width={300}
              />
              <HStack gap={2} align="end">
                <Selector
                  label="筆數上限"
                  size="sm"
                  value={limit}
                  onChange={(v) => setLimit(v || '500')}
                  options={[
                    { value: '200', label: '200 筆' },
                    { value: '500', label: '500 筆' },
                    { value: '1000', label: '1,000 筆' },
                    { value: '2000', label: '2,000 筆' },
                  ]}
                  width={120}
                />
                <Button
                  label="執行查詢"
                  size="sm"
                  variant="primary"
                  isLoading={running}
                  onClick={() => void handleRunQuery()}
                />
                <Button
                  label="匯出 CSV"
                  size="sm"
                  variant="secondary"
                  isDisabled={!result || normalizedRows.length === 0}
                  onClick={() => void handleExportCsv()}
                />
              </HStack>
            </HStack>

            <TextArea
              label="DuckDB 唯讀 SQL 查詢語法"
              value={sql}
              onChange={setSql}
              rows={10}
              placeholder="SELECT * FROM v_realized_trades LIMIT 50;"
            />

            {error ? <Banner status="error" title="SQL 執行錯誤" description={error} /> : null}
            {exportMsg ? (
              <Banner
                status="success"
                title="CSV 匯出完成"
                description={exportMsg}
                isDismissable
                onDismiss={() => setExportMsg(null)}
              />
            ) : null}

            {result ? (
              <HStack gap={3} align="center">
                <Badge variant="success" label={`共 ${result.row_count} 筆`} />
                <Text color="secondary" size="sm" hasTabularNumbers>
                  查詢耗時：{result.elapsed_ms?.toFixed(1) ?? '—'} ms · 欄位數：
                  {result.columns.length}
                </Text>
              </HStack>
            ) : null}

            <Table
              data={normalizedRows}
              columns={tableColumns}
              idKey="__row_idx"
              density="compact"
              hasHover
              isStriped
              emptyState={
                <EmptyState
                  title={result ? '查詢結果為 0 筆' : '尚未執行查詢'}
                  description="選擇任一預設查詢範本或自行撰寫唯讀 SELECT 語法，點擊「執行查詢」。"
                  isCompact
                />
              }
            />
          </VStack>
        </Card>
      </Grid>
    </VStack>
  );
}
