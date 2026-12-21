import { useEffect, useRef, useState } from 'react';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { CheckboxInput } from '@astryxdesign/core/CheckboxInput';
import { DateInput } from '@astryxdesign/core/DateInput';
import { Divider } from '@astryxdesign/core/Divider';
import { Drawer, DrawerHeader } from '@astryxdesign/core/Drawer';
import { HStack } from '@astryxdesign/core/HStack';
import { Layout, LayoutContent } from '@astryxdesign/core/Layout';
import { ProgressBar } from '@astryxdesign/core/ProgressBar';
import { Text } from '@astryxdesign/core/Text';
import { VStack } from '@astryxdesign/core/VStack';
import type { DahowApiClient } from '../lib/api';
import { formatIsoDateOffset, formatYearStart, toIsoDate } from '../lib/format';
import type { SyncProgressEvent, SyncReport } from '../lib/types';

interface SyncPanelProps {
  api: DahowApiClient;
  isOpen: boolean;
  onOpenChange: (open: boolean) => void;
  onSyncComplete: () => void;
}

export function SyncPanel({ api, isOpen, onOpenChange, onSyncComplete }: SyncPanelProps) {
  const [beginDate, setBeginDate] = useState<string>(formatIsoDateOffset(-90));
  const [endDate, setEndDate] = useState<string>(formatIsoDateOffset(0));
  const [fetchDetails, setFetchDetails] = useState<boolean>(true);
  const [force, setForce] = useState<boolean>(false);

  const [scopeRealized, setScopeRealized] = useState<boolean>(true);
  const [scopePositions, setScopePositions] = useState<boolean>(true);
  const [scopeRegulatory, setScopeRegulatory] = useState<boolean>(true);
  const [scopeIndex, setScopeIndex] = useState<boolean>(true);
  const [scopeDailyQuotes, setScopeDailyQuotes] = useState<boolean>(false);

  const [jobId, setJobId] = useState<string | null>(null);
  const [isSyncing, setIsSyncing] = useState<boolean>(false);
  const [progress, setProgress] = useState<SyncProgressEvent | null>(null);
  const [report, setReport] = useState<SyncReport | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const esRef = useRef<EventSource | null>(null);

  useEffect(() => {
    return () => {
      esRef.current?.close();
      esRef.current = null;
    };
  }, []);

  const applyRange = (start: string) => {
    setBeginDate(start);
    setEndDate(formatIsoDateOffset(0));
  };

  const handleStartSync = async () => {
    const scopes: string[] = [];
    if (scopeRealized) scopes.push('realized', 'summary');
    if (scopePositions) scopes.push('positions', 'trading_limits');
    if (scopeRegulatory) scopes.push('regulatory');
    if (scopeIndex) scopes.push('index');
    if (scopeDailyQuotes) scopes.push('daily_quotes');

    if (scopes.length === 0) {
      setErrorMsg('請至少勾選一項同步資料範圍。');
      return;
    }

    setErrorMsg(null);
    setReport(null);
    setProgress({ message: '正在啟動增量同步作業…', fraction: 0.05 });
    setIsSyncing(true);

    try {
      const res = await api.startSyncJob({
        begin_date: beginDate,
        end_date: endDate,
        fetch_details: fetchDetails,
        force,
        scopes,
      });
      setJobId(res.job_id);
      esRef.current?.close();
      esRef.current = api.subscribeSyncEvents(res.job_id, {
        onProgress: (ev) => {
          setProgress(ev);
        },
        onDone: (rep) => {
          setReport(rep);
          setProgress({ message: '同步完成', fraction: 1 });
          setIsSyncing(false);
          setJobId(null);
          onSyncComplete();
        },
        onError: (msg) => {
          setErrorMsg(msg);
          setIsSyncing(false);
          setJobId(null);
        },
      });
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '啟動同步失敗');
      setIsSyncing(false);
    }
  };

  const handleCancelSync = async () => {
    if (!jobId) {
      return;
    }
    try {
      await api.cancelSyncJob(jobId);
      esRef.current?.close();
      esRef.current = null;
      setIsSyncing(false);
      setJobId(null);
      setProgress({ message: '已中止同步作業', fraction: 0 });
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '中止同步失敗');
    }
  };

  const handleClearCache = async () => {
    setErrorMsg(null);
    try {
      await api.clearCache();
      setReport({ status: 'cleared', message: '本地快取已清除，請重新執行同步。' });
      onSyncComplete();
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '清除快取失敗');
    }
  };

  const pctValue = progress?.fraction !== undefined ? Math.round(progress.fraction * 100) : 0;

  return (
    <Drawer isOpen={isOpen} onOpenChange={onOpenChange} label="增量同步控制" width={460}>
      <Layout
        header={
          <DrawerHeader
            title="增量資料同步（唯讀）"
            subtitle="遵循 Shioaji 節流規範與 500MB 每日查詢額度"
            onOpenChange={onOpenChange}
            hasDivider
          />
        }
        content={
          <LayoutContent padding={4}>
            <VStack gap={4}>
              <Banner
                status="info"
                title="安全唯讀同步"
                description="系統僅呼叫唯讀查詢 API（subscribe_trade=False），並於完成後自動登出釋放連線。已同步區間會跳過重複下載。"
              />

              <VStack gap={2}>
                <Text type="label" weight="semibold">
                  快速區間選擇
                </Text>
                <HStack gap={2} wrap="wrap">
                  <Button
                    label="近 3 個月"
                    size="sm"
                    variant="secondary"
                    onClick={() => applyRange(formatIsoDateOffset(-90))}
                  />
                  <Button
                    label="今年以來"
                    size="sm"
                    variant="secondary"
                    onClick={() => applyRange(formatYearStart())}
                  />
                  <Button
                    label="近 1 年"
                    size="sm"
                    variant="secondary"
                    onClick={() => applyRange(formatIsoDateOffset(-365))}
                  />
                  <Button
                    label="近 3 年"
                    size="sm"
                    variant="secondary"
                    onClick={() => applyRange(formatIsoDateOffset(-1095))}
                  />
                </HStack>
              </VStack>

              <HStack gap={3}>
                <DateInput
                  label="開始日期"
                  value={toIsoDate(beginDate)}
                  onChange={(v) => {
                    if (v) setBeginDate(v);
                  }}
                  width="100%"
                />
                <DateInput
                  label="結束日期"
                  value={toIsoDate(endDate)}
                  onChange={(v) => {
                    if (v) setEndDate(v);
                  }}
                  width="100%"
                />
              </HStack>

              <Divider />

              <VStack gap={2}>
                <Text type="label" weight="semibold">
                  同步資料範圍
                </Text>
                <CheckboxInput
                  label="已實現損益與買進配對明細"
                  description="自動以 360 天切段增量同步，避免超過 12 個月上限"
                  value={scopeRealized}
                  onChange={setScopeRealized}
                />
                <CheckboxInput
                  label="現股持股（精確股數）、分批買進明細、T+0/1/2 交割款與餘額"
                  description="盤中 08:30–15:00 一併更新電子／資券額度"
                  value={scopePositions}
                  onChange={setScopePositions}
                />
                <CheckboxInput
                  label="監理風控名單（處置股、注意股）"
                  value={scopeRegulatory}
                  onChange={setScopeRegulatory}
                />
                <CheckboxInput
                  label="大盤結構（IX0001 / IX0043 32 產業與成分股權重）"
                  value={scopeIndex}
                  onChange={setScopeIndex}
                />
                <CheckboxInput
                  label="全市場每日行情（daily_quotes，約 2,000+ 檔）"
                  description="單次請求涵蓋全市場日 OHLCV 與成交額"
                  value={scopeDailyQuotes}
                  onChange={setScopeDailyQuotes}
                />
              </VStack>

              <Divider />

              <VStack gap={2}>
                <Text type="label" weight="semibold">
                  進階選項
                </Text>
                <CheckboxInput
                  label="補抓尚未載入的已實現買進明細 (fetch_details)"
                  value={fetchDetails}
                  onChange={setFetchDetails}
                />
                <CheckboxInput
                  label="強制覆蓋重抓已快取區間 (force)"
                  value={force}
                  onChange={setForce}
                />
              </VStack>

              <HStack gap={2}>
                <Button
                  label={isSyncing ? '同步進行中…' : '開始增量同步'}
                  variant="primary"
                  isLoading={isSyncing}
                  isDisabled={isSyncing}
                  onClick={handleStartSync}
                  width="100%"
                />
                {isSyncing ? (
                  <Button
                    label="中止"
                    variant="destructive"
                    onClick={handleCancelSync}
                  />
                ) : null}
              </HStack>

              {progress ? (
                <VStack gap={1.5}>
                  <ProgressBar
                    label={progress.message}
                    value={pctValue}
                    max={100}
                    hasValueLabel
                    variant={pctValue >= 100 ? 'success' : 'accent'}
                  />
                </VStack>
              ) : null}

              {errorMsg ? (
                <Banner status="error" title="同步發生錯誤" description={errorMsg} />
              ) : null}

              {report ? (
                <Banner
                  status="success"
                  title="同步作業完成"
                  description={
                    report.message ||
                    (report.report
                      ? [
                          report.report.profit_loss_synced !== undefined
                            ? `已實現 ${report.report.profit_loss_synced} 筆`
                            : null,
                          report.report.positions_synced !== undefined
                            ? `持股 ${report.report.positions_synced} 檔`
                            : null,
                          report.report.daily_quotes_synced
                            ? `每日行情 ${report.report.daily_quotes_synced} 檔`
                            : null,
                          report.report.api_calls !== undefined
                            ? `API ${report.report.api_calls} 次`
                            : null,
                        ]
                          .filter(Boolean)
                          .join(' · ') || '資料已更新至本地 SQLite 快取'
                      : report.synced_counts
                        ? Object.entries(report.synced_counts)
                            .map(([k, v]) => `${k}: ${v}`)
                            .join(' · ')
                        : '資料已更新至本地 SQLite 快取')
                  }
                />
              ) : null}

              <Divider />

              <HStack justify="between" align="center">
                <Text type="supporting" color="secondary" size="sm">
                  如需重置本地 SQLite 同步紀錄
                </Text>
                <Button
                  label="清除本地快取"
                  size="sm"
                  variant="ghost"
                  isDisabled={isSyncing}
                  onClick={handleClearCache}
                />
              </HStack>
            </VStack>
          </LayoutContent>
        }
      />
    </Drawer>
  );
}
