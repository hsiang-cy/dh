import type {
  AccountBalanceResponse,
  BackendConfig,
  ContractInfoResponse,
  ContractSearchItem,
  CreditRefreshResponse,
  CreditRefreshRow,
  DailyQuotesResponse,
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
  ScannersResponse,
  SettlementItem,
  SnapshotData,
  SnapshotRefreshResponse,
  SqlPresetsResponse,
  SqlQueryResponse,
  StreamStateResponse,
  SymbolTradesResponse,
  StreamSubscriptionRequest,
  SymbolPnlItem,
  SyncJobRequest,
  SyncProgressEvent,
  SyncReport,
  TicksResponse,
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

  async getMeta(): Promise<MetaResponse> {
    const raw = await this.request<MetaResponse>('GET', '/api/meta');
    let accBalance = raw.acc_balance ?? null;
    if (accBalance === null && raw.last_balance !== undefined && raw.last_balance !== null && raw.last_balance !== '') {
      const parsed = Number(raw.last_balance);
      if (!Number.isNaN(parsed)) {
        accBalance = parsed;
      }
    }
    return {
      ...raw,
      acc_balance: accBalance,
      last_sync: raw.last_sync ?? raw.last_sync_at ?? null,
      offline: raw.offline ?? raw.offline_mode,
    };
  }

  getAccountBalance(): Promise<AccountBalanceResponse> {
    return this.request<AccountBalanceResponse>('GET', '/api/account/balance');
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

  getSymbolTrades(code: string): Promise<SymbolTradesResponse> {
    return this.request<SymbolTradesResponse>(
      'GET',
      `/api/symbols/${encodeURIComponent(code)}/trades`,
    );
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
  async getScanners(params: {
    scanner_type: string;
    date?: string;
    count?: number;
    descending?: boolean;
    ascending?: boolean;
    refresh?: boolean;
  }): Promise<ScannersResponse> {
    const res = await this.request<ScannersResponse | ScannersResponse['items']>('GET', '/api/market/scanners', {
      query: params,
    });
    if (Array.isArray(res)) {
      return { scanner_type: params.scanner_type, trade_date: params.date || '', items: res };
    }
    return {
      scanner_type: res.scanner_type || params.scanner_type,
      trade_date: res.trade_date || '',
      items: Array.isArray(res.items) ? res.items : [],
    };
  }

  async getDailyQuotes(params: {
    date?: string;
    keyword?: string;
    min_amount?: number;
    min_amplitude?: number;
    sort_by?: string;
    limit?: number;
    refresh?: boolean;
  }): Promise<DailyQuotesResponse> {
    const res = await this.request<DailyQuotesResponse | DailyQuotesResponse['items']>(
      'GET',
      '/api/market/daily-quotes',
      { query: params },
    );
    if (Array.isArray(res)) {
      return { trade_date: params.date || '', total: res.length, breadth: null, items: res };
    }
    return {
      trade_date: res.trade_date || '',
      total: res.total ?? (Array.isArray(res.items) ? res.items.length : 0),
      breadth: res.breadth ?? null,
      items: Array.isArray(res.items) ? res.items : [],
    };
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

  deleteWatchlistItem(
    watchlistId: number,
    code: string,
    opts?: { region?: string; security_type?: string },
  ): Promise<{ deleted?: boolean }> {
    return this.request<{ deleted?: boolean }>(
      'DELETE',
      `/api/watchlists/${watchlistId}/items/${encodeURIComponent(code)}`,
      { query: opts },
    );
  }

  async refreshSnapshots(
    items: Array<{ region: string; security_type: string; code: string }>,
  ): Promise<SnapshotRefreshResponse> {
    const res = await this.request<SnapshotRefreshResponse | SnapshotData[]>(
      'POST',
      '/api/market/snapshots/refresh',
      { body: { items } },
    );
    if (Array.isArray(res)) {
      return { refreshed: res.length, offline: false, items: res };
    }
    return {
      refreshed: res.refreshed ?? (Array.isArray(res.items) ? res.items.length : 0),
      offline: Boolean(res.offline),
      items: Array.isArray(res.items) ? res.items : [],
    };
  }

  // Tab 5: Stock Quotes, K-Bars & Ticks
  searchContracts(q: string, region?: string, limit = 30): Promise<ContractSearchItem[]> {
    return this.request<ContractSearchItem[]>('GET', '/api/contracts/search', {
      query: { q, region, limit },
    });
  }

  getContractInfo(region: string, code: string, securityType?: string): Promise<ContractInfoResponse> {
    return this.request<ContractInfoResponse>(
      'GET',
      `/api/contracts/${encodeURIComponent(region)}/${encodeURIComponent(code)}/info`,
      { query: { security_type: securityType } },
    );
  }

  getKbars(params: {
    region: string;
    code: string;
    security_type?: string;
    start?: string;
    end?: string;
    interval: string;
    refresh?: boolean;
  }): Promise<KbarPoint[]> {
    return this.request<KbarPoint[]>('GET', '/api/market/kbars', { query: params });
  }

  async getTicks(params: { region: string; code: string; date?: string }): Promise<TicksResponse> {
    const res = await this.request<TicksResponse | TicksResponse['items']>('GET', '/api/market/ticks', {
      query: params,
    });
    if (Array.isArray(res)) {
      return {
        region: params.region,
        code: params.code,
        date: params.date || '',
        offline: false,
        items: res,
      };
    }
    return {
      region: res.region || params.region,
      code: res.code || params.code,
      date: res.date || params.date || '',
      offline: Boolean(res.offline),
      remaining_daily_quota: res.remaining_daily_quota,
      items: Array.isArray(res.items) ? res.items : [],
    };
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

  getCredit(codes?: string[]): Promise<CreditRefreshRow[]> {
    return this.request<CreditRefreshRow[]>('GET', '/api/risk/credit', {
      query: codes && codes.length > 0 ? { codes: codes.join(',') } : undefined,
    });
  }

  async refreshCredit(codes: string[]): Promise<CreditRefreshResponse> {
    const res = await this.request<CreditRefreshResponse | CreditRefreshRow[]>(
      'POST',
      '/api/risk/credit/refresh',
      { body: { codes } },
    );
    if (Array.isArray(res)) {
      return { offline: false, credit_count: res.length, short_source_count: 0, items: res };
    }
    return {
      offline: Boolean(res.offline),
      credit_count: res.credit_count ?? 0,
      short_source_count: res.short_source_count ?? 0,
      items: Array.isArray(res.items) ? res.items : [],
    };
  }

  getIndexComponents(indexCode: string, refresh = false): Promise<IndexComponentsResponse> {
    return this.request<IndexComponentsResponse>(
      'GET',
      `/api/market/index-components/${encodeURIComponent(indexCode)}`,
      { query: { refresh } },
    );
  }

  // Tab 7: Live Streaming (Zero-Quota SSE)
  getStreamSubscriptions(): Promise<StreamStateResponse> {
    return this.request<StreamStateResponse>('GET', '/api/stream/subscriptions');
  }

  updateStreamSubscriptions(payload: StreamSubscriptionRequest): Promise<StreamStateResponse> {
    return this.request<StreamStateResponse>('POST', '/api/stream/subscriptions', {
      body: payload,
    });
  }

  clearStreamSubscriptions(): Promise<StreamStateResponse> {
    return this.request<StreamStateResponse>('DELETE', '/api/stream/subscriptions');
  }

  openStreamEvents(handlers: {
    onEvent: (eventType: string, payload: Record<string, unknown>) => void;
    onOpen?: () => void;
    onError?: () => void;
  }): EventSource {
    const es = new EventSource(this.sseUrl('/api/stream/events'));
    const eventTypes = [
      'connected',
      'status',
      'tick',
      'bidask',
      'odd_tick',
      'kbar_1m',
      'us_tick',
      'us_halt',
      'calc_index',
      'index_contrib',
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
