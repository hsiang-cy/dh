import type {
  BackendConfig,
  ContractInfoResponse,
  ContractSearchItem,
  CreditRefreshRow,
  DailyQuoteRow,
  DcaVsLotItem,
  HealthResponse,
  IndexComponentsResponse,
  KbarPoint,
  MetaResponse,
  MonthlyPnlItem,
  NetWorthItem,
  NoticeRow,
  OverviewKpis,
  PositionsResponse,
  PunishRow,
  RealizedDetailItem,
  RealizedListResponse,
  RealizedSummaryResponse,
  RiskRadarRow,
  ScannerRow,
  SettlementItem,
  SnapshotData,
  SqlPresetsResponse,
  SqlQueryResponse,
  StreamSubscriptionRequest,
  SymbolPnlItem,
  SyncJobRequest,
  SyncProgressEvent,
  SyncReport,
  TickRow,
  TradingLimitsResponse,
  WatchlistGroup,
} from './types';

export class ApiError extends Error {
  status: number;
  code: string;

  constructor(message: string, status = 0, code = 'API_ERROR') {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
  }
}

function buildQuery(params: Record<string, string | number | boolean | undefined | null>): string {
  const qs = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== '') {
      qs.set(k, String(v));
    }
  }
  const str = qs.toString();
  return str ? `?${str}` : '';
}

export class DahowApiClient {
  private config: BackendConfig;

  constructor(config: BackendConfig) {
    this.config = config;
  }

  setConfig(config: BackendConfig) {
    this.config = config;
  }

  getConfig(): BackendConfig {
    return this.config;
  }

  private url(path: string, query?: Record<string, string | number | boolean | undefined | null>): string {
    const q = query ? buildQuery(query) : '';
    return `${this.config.baseUrl}${path}${q}`;
  }

  private sseUrl(path: string, query?: Record<string, string | number | boolean | undefined | null>): string {
    const merged: Record<string, string | number | boolean | undefined | null> = {
      ...(query || {}),
    };
    if (this.config.token) {
      merged.token = this.config.token;
    }
    return this.url(path, merged);
  }

  private async request<T>(
    method: 'GET' | 'POST' | 'DELETE',
    path: string,
    options?: {
      query?: Record<string, string | number | boolean | undefined | null>;
      body?: unknown;
      signal?: AbortSignal;
    },
  ): Promise<T> {
    const headers: Record<string, string> = {
      Accept: 'application/json',
    };
    if (this.config.token) {
      headers['X-Dahow-Token'] = this.config.token;
    }
    if (options?.body !== undefined) {
      headers['Content-Type'] = 'application/json';
    }

    const res = await fetch(this.url(path, options?.query), {
      method,
      headers,
      body: options?.body !== undefined ? JSON.stringify(options.body) : undefined,
      signal: options?.signal,
    });

    if (!res.ok) {
      let msg = `HTTP ${res.status}`;
      let code = 'HTTP_ERROR';
      try {
        const errBody = (await res.json()) as {
          error?: { code?: string; message?: string };
          detail?: string;
        };
        if (errBody.error?.message) {
          msg = errBody.error.message;
          code = errBody.error.code || code;
        } else if (errBody.detail) {
          msg = errBody.detail;
        }
      } catch {
        // Ignore parse error on non-JSON error bodies
      }
      throw new ApiError(msg, res.status, code);
    }

    return (await res.json()) as T;
  }

  // System & Sync
  getHealth(): Promise<HealthResponse> {
    return this.request<HealthResponse>('GET', '/api/health');
  }

  getMeta(): Promise<MetaResponse> {
    return this.request<MetaResponse>('GET', '/api/meta');
  }

  startSyncJob(req: SyncJobRequest): Promise<{ job_id: string }> {
    return this.request<{ job_id: string }>('POST', '/api/sync/jobs', { body: req });
  }

  cancelSyncJob(jobId: string): Promise<{ cancelled: boolean }> {
    return this.request<{ cancelled: boolean }>('DELETE', `/api/sync/jobs/${encodeURIComponent(jobId)}`);
  }

  subscribeSyncEvents(
    jobId: string,
    handlers: {
      onProgress?: (ev: SyncProgressEvent) => void;
      onDone?: (report: SyncReport) => void;
      onError?: (msg: string) => void;
    },
  ): EventSource {
    const es = new EventSource(this.sseUrl(`/api/sync/jobs/${encodeURIComponent(jobId)}/events`));
    es.addEventListener('progress', (e) => {
      try {
        handlers.onProgress?.(JSON.parse((e as MessageEvent).data) as SyncProgressEvent);
      } catch {
        // Ignore malformed progress event
      }
    });
    es.addEventListener('done', (e) => {
      try {
        handlers.onDone?.(JSON.parse((e as MessageEvent).data) as SyncReport);
      } catch {
        handlers.onDone?.({ status: 'done' });
      }
      es.close();
    });
    es.addEventListener('error', (e) => {
      const data = (e as MessageEvent).data;
      if (typeof data === 'string' && data.length > 0) {
        try {
          const parsed = JSON.parse(data) as { message?: string };
          handlers.onError?.(parsed.message || data);
        } catch {
          handlers.onError?.(data);
        }
      } else if (es.readyState === EventSource.CLOSED) {
        handlers.onError?.('同步連線已關閉');
      }
      es.close();
    });
    return es;
  }

  clearCache(): Promise<{ cleared: boolean }> {
    return this.request<{ cleared: boolean }>('POST', '/api/cache/clear', { body: { confirm: true } });
  }

  // Tab 1: Overview
  getOverviewKpis(params: {
    start_date?: string;
    end_date?: string;
    keyword?: string;
    pnl_filter?: string;
  }): Promise<OverviewKpis> {
    return this.request<OverviewKpis>('GET', '/api/overview/kpis', { query: params });
  }

  getOverviewMonthly(params: {
    start_date?: string;
    end_date?: string;
    keyword?: string;
    pnl_filter?: string;
  }): Promise<MonthlyPnlItem[]> {
    return this.request<MonthlyPnlItem[]>('GET', '/api/overview/monthly', { query: params });
  }

  getOverviewSymbols(params: {
    start_date?: string;
    end_date?: string;
    keyword?: string;
    pnl_filter?: string;
  }): Promise<SymbolPnlItem[]> {
    return this.request<SymbolPnlItem[]>('GET', '/api/overview/symbols', { query: params });
  }

  getOverviewNetWorth(): Promise<NetWorthItem[]> {
    return this.request<NetWorthItem[]>('GET', '/api/overview/net-worth');
  }

  getSettlements(): Promise<SettlementItem[]> {
    return this.request<SettlementItem[]>('GET', '/api/account/settlements');
  }

  getTradingLimits(): Promise<TradingLimitsResponse> {
    return this.request<TradingLimitsResponse>('GET', '/api/account/trading-limits');
  }

  // Tab 2: Realized P&L
  getRealized(params: {
    start_date?: string;
    end_date?: string;
    keyword?: string;
    pnl_filter?: string;
    sort_by?: string;
    page?: number;
    page_size?: number;
  }): Promise<RealizedListResponse> {
    return this.request<RealizedListResponse>('GET', '/api/realized', { query: params });
  }

  getRealizedDetails(plId: number | string): Promise<RealizedDetailItem[]> {
    return this.request<RealizedDetailItem[]>('GET', `/api/realized/${encodeURIComponent(String(plId))}/details`);
  }

  getRealizedSummary(params: { start_date?: string; end_date?: string }): Promise<RealizedSummaryResponse> {
    return this.request<RealizedSummaryResponse>('GET', '/api/realized/summary', { query: params });
  }

  // Tab 3: Positions & Settlements
  getPositions(keyword?: string): Promise<PositionsResponse> {
    return this.request<PositionsResponse>('GET', '/api/positions', { query: { keyword } });
  }

  getPositionsDcaVsLot(): Promise<DcaVsLotItem[]> {
    return this.request<DcaVsLotItem[]>('GET', '/api/positions/dca-vs-lot');
  }

  // Tab 4: Market Scanners, Daily Quotes & Watchlists
  getScanners(params: {
    scanner_type: string;
    date?: string;
    count?: number;
    ascending?: boolean;
    refresh?: boolean;
  }): Promise<ScannerRow[]> {
    return this.request<ScannerRow[]>('GET', '/api/market/scanners', { query: params });
  }

  getDailyQuotes(params: {
    date?: string;
    min_amount?: number;
    min_amplitude?: number;
    sort_by?: string;
    limit?: number;
  }): Promise<DailyQuoteRow[]> {
    return this.request<DailyQuoteRow[]>('GET', '/api/market/daily-quotes', { query: params });
  }

  getWatchlists(): Promise<WatchlistGroup[]> {
    return this.request<WatchlistGroup[]>('GET', '/api/watchlists');
  }

  createWatchlist(name: string): Promise<WatchlistGroup> {
    return this.request<WatchlistGroup>('POST', '/api/watchlists', { body: { name } });
  }

  deleteWatchlist(id: number): Promise<{ deleted?: boolean }> {
    return this.request<{ deleted?: boolean }>('DELETE', `/api/watchlists/${id}`);
  }

  addWatchlistItem(
    watchlistId: number,
    item: { region: string; security_type: string; code: string; note?: string },
  ): Promise<{ added?: boolean }> {
    return this.request<{ added?: boolean }>('POST', `/api/watchlists/${watchlistId}/items`, { body: item });
  }

  deleteWatchlistItem(watchlistId: number, code: string): Promise<{ deleted?: boolean }> {
    return this.request<{ deleted?: boolean }>(
      'DELETE',
      `/api/watchlists/${watchlistId}/items/${encodeURIComponent(code)}`,
    );
  }

  refreshSnapshots(
    items: Array<{ region: string; security_type: string; code: string }>,
  ): Promise<SnapshotData[]> {
    return this.request<SnapshotData[]>('POST', '/api/market/snapshots/refresh', { body: { items } });
  }

  // Tab 5: Stock Quotes, K-Bars & Ticks
  searchContracts(q: string, region?: string, limit = 30): Promise<ContractSearchItem[]> {
    return this.request<ContractSearchItem[]>('GET', '/api/contracts/search', {
      query: { q, region, limit },
    });
  }

  getContractInfo(region: string, code: string): Promise<ContractInfoResponse> {
    return this.request<ContractInfoResponse>(
      'GET',
      `/api/contracts/${encodeURIComponent(region)}/${encodeURIComponent(code)}/info`,
    );
  }

  getKbars(params: {
    region: string;
    code: string;
    start?: string;
    end?: string;
    interval: string;
  }): Promise<KbarPoint[]> {
    return this.request<KbarPoint[]>('GET', '/api/market/kbars', { query: params });
  }

  getTicks(params: { region: string; code: string; date?: string }): Promise<TickRow[]> {
    return this.request<TickRow[]>('GET', '/api/market/ticks', { query: params });
  }

  // Tab 6: Chips, Risk & Index Components
  getRiskRadar(): Promise<RiskRadarRow[]> {
    return this.request<RiskRadarRow[]>('GET', '/api/risk/radar');
  }

  getPunish(refresh = false): Promise<PunishRow[]> {
    return this.request<PunishRow[]>('GET', '/api/risk/punish', { query: { refresh } });
  }

  getNotice(refresh = false): Promise<NoticeRow[]> {
    return this.request<NoticeRow[]>('GET', '/api/risk/notice', { query: { refresh } });
  }

  refreshCredit(codes: string[]): Promise<CreditRefreshRow[]> {
    return this.request<CreditRefreshRow[]>('POST', '/api/risk/credit/refresh', { body: { codes } });
  }

  getIndexComponents(indexCode: string, refresh = false): Promise<IndexComponentsResponse> {
    return this.request<IndexComponentsResponse>(
      'GET',
      `/api/market/index-components/${encodeURIComponent(indexCode)}`,
      { query: { refresh } },
    );
  }

  // Tab 7: Live Streaming (Zero-Quota SSE)
  updateStreamSubscriptions(payload: StreamSubscriptionRequest): Promise<{ active_subscriptions?: number }> {
    return this.request<{ active_subscriptions?: number }>('POST', '/api/stream/subscriptions', {
      body: payload,
    });
  }

  openStreamEvents(handlers: {
    onEvent: (eventType: string, payload: Record<string, unknown>) => void;
    onOpen?: () => void;
    onError?: () => void;
  }): EventSource {
    const es = new EventSource(this.sseUrl('/api/stream/events'));
    const eventTypes = [
      'tick',
      'bidask',
      'odd_tick',
      'kbar_1m',
      'us_tick',
      'us_halt',
      'calc_index',
      'industry_contrib',
      'scanner_signal',
      'message',
    ];
    es.onopen = () => handlers.onOpen?.();
    es.onerror = () => handlers.onError?.();
    for (const type of eventTypes) {
      es.addEventListener(type, (e) => {
        try {
          const parsed = JSON.parse((e as MessageEvent).data) as Record<string, unknown>;
          handlers.onEvent(type, parsed);
        } catch {
          // Ignore non-JSON keepalive frames
        }
      });
    }
    return es;
  }

  // Tab 8: DuckDB SQL Workbench
  getSqlPresets(): Promise<SqlPresetsResponse> {
    return this.request<SqlPresetsResponse>('GET', '/api/sql/presets');
  }

  runSqlQuery(sql: string, limit = 500): Promise<SqlQueryResponse> {
    return this.request<SqlQueryResponse>('POST', '/api/sql/query', {
      body: { sql, limit },
    });
  }
}
