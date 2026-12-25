import { useCallback, useEffect, useMemo, useState } from 'react';
import { AppShell } from '@astryxdesign/core/AppShell';
import { Badge } from '@astryxdesign/core/Badge';
import { Banner } from '@astryxdesign/core/Banner';
import { Button } from '@astryxdesign/core/Button';
import { Divider } from '@astryxdesign/core/Divider';
import { Heading } from '@astryxdesign/core/Heading';
import { HStack } from '@astryxdesign/core/HStack';
import { ProgressBar } from '@astryxdesign/core/ProgressBar';
import {
  SideNav,
  SideNavHeading,
  SideNavItem,
  SideNavSection,
} from '@astryxdesign/core/SideNav';
import { Spinner } from '@astryxdesign/core/Spinner';
import { StatusDot } from '@astryxdesign/core/StatusDot';
import { Text } from '@astryxdesign/core/Text';
import { Theme } from '@astryxdesign/core/theme';
import { TopNav } from '@astryxdesign/core/TopNav';
import { VStack } from '@astryxdesign/core/VStack';
import { defaultThemeSlug, themes } from './astryx-themes';
import { SyncPanel } from './components/SyncPanel';
import { DahowApiClient } from './lib/api';
import { formatCurrency } from './lib/format';
import { resolveBackendConfig, restartNativeBackend } from './lib/platform';
import type { BackendConfig, MetaResponse } from './lib/types';
import { PositionsTab } from './tabs/PositionsTab';
import { SymbolTradesTab } from './tabs/SymbolTradesTab';

type TabKey = 'positions' | 'trades';

type ThemeMode = 'system' | 'light' | 'dark';

const THEME_STORAGE_KEY = 'dahow_theme_mode';

function readInitialThemeMode(): ThemeMode {
  try {
    const saved = localStorage.getItem(THEME_STORAGE_KEY);
    if (saved === 'light' || saved === 'dark' || saved === 'system') {
      return saved;
    }
  } catch {
    // Ignore storage error
  }
  return 'system';
}

export default function App() {
  const [themeMode, setThemeMode] = useState<ThemeMode>(readInitialThemeMode);
  const [activeTab, setActiveTab] = useState<TabKey>('positions');
  const [tradeSymbol, setTradeSymbol] = useState<string>('');
  const [syncOpen, setSyncOpen] = useState<boolean>(false);
  const [refreshNonce, setRefreshNonce] = useState<number>(0);

  const [config, setConfig] = useState<BackendConfig | null>(null);
  const [meta, setMeta] = useState<MetaResponse | null>(null);
  const [offline, setOffline] = useState<boolean>(false);
  const [booting, setBooting] = useState<boolean>(true);
  const [statusError, setStatusError] = useState<string | null>(null);

  const api = useMemo(
    () =>
      new DahowApiClient(
        config || { baseUrl: '', token: '', env: 'browser', status: 'booting' },
      ),
    [config],
  );

  const refreshSystemStatus = useCallback(async (client: DahowApiClient) => {
    try {
      const [, m] = await Promise.all([
        client.getHealth(),
        client.getMeta().catch(() => null),
      ]);
      setMeta(m);
      setOffline(false);
      setStatusError(null);
    } catch (err) {
      setOffline(true);
      setStatusError(
        err instanceof Error
          ? `後端未連線：${err.message}`
          : '無法連線至 Dahow 本機後端服務',
      );
    }
  }, []);

  const bootstrap = useCallback(async () => {
    setBooting(true);
    const resolved = await resolveBackendConfig();
    setConfig(resolved);
    const client = new DahowApiClient(resolved);
    await refreshSystemStatus(client);
    setBooting(false);
  }, [refreshSystemStatus]);

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  const handleCycleTheme = () => {
    setThemeMode((curr) => {
      const next: ThemeMode =
        curr === 'system' ? 'light' : curr === 'light' ? 'dark' : 'system';
      try {
        localStorage.setItem(THEME_STORAGE_KEY, next);
      } catch {
        // Ignore storage error
      }
      return next;
    });
  };

  const handleSelectSymbol = useCallback((code: string) => {
    setTradeSymbol(code);
    setActiveTab('trades');
  }, []);

  const handleSyncComplete = useCallback(() => {
    setRefreshNonce((n) => n + 1);
    void refreshSystemStatus(api);
  }, [api, refreshSystemStatus]);

  const handleRestartBackend = async () => {
    const restarted = await restartNativeBackend();
    if (restarted) {
      await bootstrap();
    } else {
      await refreshSystemStatus(api);
    }
  };

  const usageMb = meta?.usage_mb ?? 0;
  const usageLimitMb = meta?.usage_limit_mb ?? 500;
  const usagePct = usageLimitMb > 0 ? Math.min(100, (usageMb / usageLimitMb) * 100) : 0;

  const themeLabel =
    themeMode === 'light' ? '淺色主題' : themeMode === 'dark' ? '深色主題' : '跟隨系統';

  const envBadgeLabel =
    config?.env === 'tauri' ? 'Tauri v2' : config?.env === 'cef' ? 'CEF Chromium' : 'Web';

  const topNav = (
    <TopNav
      heading={
        <HStack gap={2} align="center">
          <Heading level={4}>Dahow</Heading>
          <Badge variant="success" label="嚴格唯讀 Read-Only" />
          <Badge variant="neutral" label={envBadgeLabel} />
        </HStack>
      }
      centerContent={
        meta?.acc_balance !== undefined && meta?.acc_balance !== null ? (
          <Text size="sm" color="secondary" hasTabularNumbers>
            交割餘額：{formatCurrency(meta.acc_balance)}
          </Text>
        ) : null
      }
      endContent={
        <HStack gap={2} align="center">
          <StatusDot
            variant={offline ? 'error' : 'success'}
            label={offline ? '離線' : '已連線'}
            isPulsing={!offline}
          />
          <Text size="sm" color="secondary">
            {offline ? '離線模式' : '後端就緒'}
          </Text>
          <Button
            label={themeLabel}
            size="sm"
            variant="ghost"
            onClick={handleCycleTheme}
          />
          <Button
            label="增量同步"
            size="sm"
            variant="primary"
            onClick={() => setSyncOpen(true)}
          />
        </HStack>
      }
    />
  );

  const sideNav = (
    <SideNav
      collapsible
      header={
        <SideNavHeading
          heading="永豐金證券"
          subheading="持股與個股交易紀錄"
        />
      }
      footer={
        <VStack gap={2} padding={2}>
          <Divider />
          <VStack gap={1}>
            <HStack justify="between" align="center">
              <Text size="xsm" color="secondary">
                每日查詢流量
              </Text>
              <Text size="xsm" weight="semibold" hasTabularNumbers>
                {usageMb.toFixed(1)} / {usageLimitMb} MB
              </Text>
            </HStack>
            <ProgressBar
              label="API 流量額度"
              isLabelHidden
              value={usagePct}
              max={100}
              variant={usagePct >= 80 ? 'warning' : 'accent'}
            />
          </VStack>
          <HStack gap={1.5}>
            <Button
              label="同步"
              size="sm"
              variant="secondary"
              width="100%"
              onClick={() => setSyncOpen(true)}
            />
            <Button
              label={config?.env === 'tauri' ? '重啟後端' : '重連'}
              size="sm"
              variant="ghost"
              width="100%"
              onClick={() => void handleRestartBackend()}
            />
          </HStack>
        </VStack>
      }
    >
      <SideNavSection title="查詢">
        <SideNavItem
          label="持股"
          isSelected={activeTab === 'positions'}
          onClick={() => setActiveTab('positions')}
        />
        <SideNavItem
          label="個股交易紀錄"
          isSelected={activeTab === 'trades'}
          onClick={() => setActiveTab('trades')}
        />
      </SideNavSection>
    </SideNav>
  );

  return (
    <Theme theme={themes[defaultThemeSlug]} mode={themeMode}>
      <AppShell topNav={topNav} sideNav={sideNav} contentPadding={5} height="fill">
        <VStack gap={4}>
          {offline ? (
            <Banner
              status="warning"
              title="離線狀態 — 無法連接本機 Dahow 後端"
              description={
                statusError ||
                '請確認後端服務已啟動，或點擊右側按鈕重新連線。'
              }
              endContent={
                <Button
                  label="重新連線"
                  size="sm"
                  variant="secondary"
                  onClick={() => void bootstrap()}
                />
              }
            />
          ) : null}

          {booting ? (
            <HStack justify="center" padding={10}>
              <Spinner size="xl" label="正在初始化 Dahow…" />
            </HStack>
          ) : (
            <>
              {activeTab === 'positions' ? (
                <PositionsTab
                  api={api}
                  refreshNonce={refreshNonce}
                  onSelectSymbol={handleSelectSymbol}
                />
              ) : null}
              {activeTab === 'trades' ? (
                <SymbolTradesTab
                  api={api}
                  refreshNonce={refreshNonce}
                  initialCode={tradeSymbol}
                  onCodeChange={setTradeSymbol}
                />
              ) : null}
            </>
          )}
        </VStack>

        <SyncPanel
          api={api}
          isOpen={syncOpen}
          onOpenChange={setSyncOpen}
          onSyncComplete={handleSyncComplete}
        />
      </AppShell>
    </Theme>
  );
}
