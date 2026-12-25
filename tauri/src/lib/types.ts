export type RuntimeEnvironment = 'tauri' | 'cef' | 'browser';

export type BackendConfig = {
  baseUrl: string;
  token: string;
  status?: string;
  env: RuntimeEnvironment;
};

export type HealthResponse = {
  status: string;
  duckdb_version?: string;
  shioaji_version?: string;
  db_path?: string;
  read_only?: boolean;
  signed?: boolean;
  connected?: boolean;
  active_subscriptions?: number;
};

export type MarketSessionStatus = {
  tw?: string;
  us?: string;
};

export type MetaResponse = {
  cache_stats?: Record<string, number | string | null>;
  usage_mb?: number;
  usage_limit_mb?: number;
  remaining_mb?: number;
  connections?: number;
  quota_warning?: boolean;
  active_subscriptions?: number;
  acc_balance?: number | null;
  last_balance?: string | number | null;
  last_balance_date?: string;
  last_sync?: string | null;
  last_sync_at?: string;
  market_session?: MarketSessionStatus;
  read_only?: boolean;
  offline?: boolean;
  offline_mode?: boolean;
};

export type AccountBalanceResponse = {
  acc_balance: number | null;
  date?: string;
  updated_at?: string;
};

export type SyncJobRequest = {
  begin_date: string;
  end_date: string;
  fetch_details: boolean;
  force: boolean;
  scopes: string[];
};

export type SyncProgressEvent = {
  message: string;
  fraction?: number;
  current?: number;
  total?: number;
};

export type SyncReport = {
  job_id?: string;
  status?: string;
  message?: string;
  report?: {
    profit_loss_synced?: number;
    positions_synced?: number;
    settlements_synced?: number;
    summaries_synced?: number;
    punish_synced?: number;
    notice_synced?: number;
    index_components_synced?: number;
    daily_quotes_synced?: number;
    scanners_synced?: number;
    credit_synced?: number;
    snapshots_synced?: number;
    contracts_resolved?: number;
    api_calls?: number;
    usage_mb?: number;
    usage_limit_mb?: number;
    warnings?: string[];
    cancelled?: boolean;
  };
  synced_counts?: Record<string, number>;
  elapsed_ms?: number;
  errors?: string[];
};

export type OverviewKpis = {
  trade_count: number;
  symbol_count: number;
  total_pnl: number;
  total_cost: number;
  total_sell_amount?: number;
  total_return_pct: number;
  win_count?: number;
  loss_count?: number;
  gross_profit: number;
  gross_loss: number;
  profit_factor: number | null;
  avg_win: number | null;
  avg_loss: number | null;
  total_fee: number;
  total_tax: number;
  avg_holding_days: number | null;
  pos_count?: number;
  pos_cost?: number;
  pos_mv?: number;
  pos_pnl?: number;
  pos_ex_div?: number;
  pos_fee?: number;
  pos_market_value?: number;
  pos_unrealized_pnl?: number;
  pos_ex_dividends?: number;
  acc_balance?: number | null;
  last_balance_date?: string;
};

export type MonthlyPnlItem = {
  month: string;
  trades: number;
  shares: number;
  buy_cost: number;
  sell_amount: number;
  pnl: number;
  return_pct: number;
  cum_pnl: number;
  fees_and_tax: number;
};

export type SymbolPnlItem = {
  code: string;
  name: string;
  trades: number;
  shares: number;
  buy_cost: number;
  sell_amount: number;
  pnl: number;
  return_pct: number;
  avg_holding_days: number | null;
  fees_and_tax: number;
};

export type NetWorthItem = {
  snapshot_date: string;
  acc_balance: number;
  total_cost: number;
  total_market_value: number;
  total_unrealized_pnl: number;
  total_ex_dividends: number;
};

export type SettlementItem = {
  t_day: number;
  date: string;
  amount: number;
};

export type TradingLimitsResponse = {
  trading_limit: number;
  trading_used: number;
  trading_available: number;
  margin_limit: number;
  margin_used: number;
  margin_available: number;
  short_limit: number;
  short_used: number;
  short_available: number;
  updated_at?: string | null;
  stale?: boolean;
  message?: string;
};

export type PositionLot = {
  buy_date?: string;
  date?: string;
  code: string;
  quantity: number;
  price?: number;
  cost: number;
  market_value?: number;
  last_price?: number;
  pnl: number;
  fee: number;
  ex_dividends: number;
  interest: number;
  dseq?: string;
  cond?: string;
};

export type PositionItem = {
  id?: number | string;
  code: string;
  name?: string;
  exchange?: string;
  category?: string;
  direction?: string;
  quantity: number;
  avg_price?: number;
  price?: number;
  last_price: number;
  total_cost?: number;
  cost?: number;
  market_value?: number;
  pnl: number;
  pnl_pct?: number;
  return_with_div_pct?: number;
  return_pct?: number;
  total_ex_dividends?: number;
  ex_dividends?: number;
  total_return_with_div?: number;
  total_fee?: number;
  lot_count?: number;
  first_buy_date?: string | null;
  yd_quantity?: number;
  cond?: string;
  is_punish?: boolean;
  punish_interval?: string;
  punish_end_date?: string;
  is_notice?: boolean;
  notice_date?: string;
  day_trade?: string;
  lots?: PositionLot[];
};

export type PositionsResponse = {
  positions: PositionItem[];
  settlements?: SettlementItem[];
  acc_balance?: number | null;
};

export type DcaVsLotItem = {
  code: string;
  name: string;
  lot_type?: string;
  lot_type_label?: string;
  buy_type?: string;
  buy_count: number;
  total_shares: number;
  total_cost: number;
  avg_cost: number;
  market_value?: number;
  unrealized_pnl: number;
  total_ex_dividends: number;
  total_return_with_div?: number;
  total_pnl_with_div?: number;
  return_with_div_pct: number;
};

export type RealizedItem = {
  id: number | string;
  date: string;
  code: string;
  name?: string;
  exchange?: string;
  quantity: number;
  sell_price?: number;
  price?: number;
  sell_amount?: number;
  buy_cost?: number;
  pnl: number;
  return_pct: number;
  holding_days?: number | null;
  total_fee?: number;
  total_tax?: number;
  cond?: string;
  dseq?: string;
  details_fetched?: boolean | number;
};

export type RealizedListResponse = {
  total: number;
  page?: number;
  page_size?: number;
  items: RealizedItem[];
};

export type SymbolTradeItem = {
  date?: string;
  side: 'buy' | 'sell' | string;
  kind?: string;
  pl_id?: number | null;
  code: string;
  quantity: number;
  price?: number;
  amount?: number;
  fee?: number;
  tax?: number;
  pnl?: number | null;
  ex_dividends?: number;
  dseq?: string;
  cond?: string;
  sell_date?: string | null;
};

export type SymbolTradesResponse = {
  code: string;
  name?: string;
  holding?: PositionItem | null;
  trades: SymbolTradeItem[];
};

export type RealizedDetailItem = {
  buy_date?: string;
  date?: string;
  code: string;
  quantity: number;
  buy_price?: number;
  price?: number;
  cost: number;
  fee: number;
  tax: number;
  ex_dividend_amt?: number;
  interest?: number;
  dseq?: string;
  trade_type?: string;
  cond?: string;
};

export type RealizedSummarySymbol = {
  code: string;
  name?: string;
  cond?: string;
  quantity: number;
  entry_price: number;
  cover_price: number;
  entry_cost: number;
  cover_cost: number;
  buy_cost: number;
  sell_cost: number;
  pnl: number;
  pnl_pct: number;
};

export type RealizedSummaryResponse = {
  source?: string;
  begin_date?: string;
  end_date?: string;
  total?: {
    entry_amount?: number;
    cover_amount?: number;
    quantity?: number;
    buy_cost?: number;
    sell_cost?: number;
    pnl?: number;
    pnl_pct?: number;
  };
  by_symbol: RealizedSummarySymbol[];
};

export type SnapshotData = {
  region?: string;
  security_type?: string;
  code: string;
  name?: string;
  exchange?: string;
  ts?: number;
  open?: number | null;
  high?: number | null;
  low?: number | null;
  close?: number | null;
  reference?: number | null;
  change_price?: number | null;
  change_rate?: number | null;
  average_price?: number | null;
  volume?: number | null;
  total_volume?: number | null;
  amount?: number | null;
  total_amount?: number | null;
  yesterday_volume?: number | null;
  volume_ratio?: number | null;
  buy_price?: number | null;
  buy_volume?: number | null;
  sell_price?: number | null;
  sell_volume?: number | null;
  ext_close?: number | null;
  session?: string;
  updated_at?: string;
};

export type WatchlistItem = {
  region: string;
  security_type: string;
  code: string;
  name?: string;
  note?: string;
  snapshot?: SnapshotData | null;
};

export type WatchlistGroup = {
  id: number;
  name: string;
  items: WatchlistItem[];
};

export type ScannerRow = {
  scanner_type?: string;
  trade_date?: string;
  rank_pos?: number;
  date?: string;
  code: string;
  name?: string;
  open?: number | null;
  high?: number | null;
  low?: number | null;
  close?: number | null;
  price_range?: number | null;
  change_price?: number | null;
  change_rate?: number | null;
  average_price?: number | null;
  total_volume?: number | null;
  total_amount?: number | null;
  volume_ratio?: number | null;
  rank_value?: number | null;
};

export type ScannersResponse = {
  scanner_type: string;
  trade_date: string;
  items: ScannerRow[];
};

export type DailyQuoteRow = {
  trade_date: string;
  code: string;
  name?: string;
  open: number;
  high: number;
  low: number;
  close: number;
  amplitude_pct?: number;
  change_pct?: number;
  volume: number;
  transactions: number;
  amount: number;
};

export type DailyMarketBreadth = {
  trade_date: string;
  stock_count: number;
  total_amount: number;
  total_volume: number;
  up_count: number;
  down_count: number;
  flat_count: number;
  avg_amplitude_pct: number;
};

export type DailyQuotesResponse = {
  trade_date: string;
  total: number;
  breadth?: DailyMarketBreadth | null;
  items: DailyQuoteRow[];
};

export type SnapshotRefreshResponse = {
  refreshed: number;
  offline: boolean;
  items: SnapshotData[];
};

export type ContractSearchItem = {
  region: string;
  security_type: string;
  code: string;
  exchange?: string;
  name: string;
  category?: string;
  currency?: string;
};

export type ContractCreditInfo = {
  code?: string;
  update_time?: string;
  system?: string;
  margin_unit?: number | null;
  short_unit?: number | null;
  margin_loan_ratio?: number | null;
  short_margin_ratio?: number | null;
  synced_at?: string;
};

export type ContractShortStockSource = {
  code?: string;
  short_stock_source?: number | null;
  ts?: number | null;
  synced_at?: string;
};

export type ContractInfoResponse = {
  region: string;
  security_type: string;
  code: string;
  exchange?: string;
  name?: string;
  category?: string;
  currency?: string;
  reference?: number | null;
  limit_up?: number | null;
  limit_down?: number | null;
  day_trade?: string;
  margin_loan_ratio?: number | null;
  short_margin_ratio?: number | null;
  margin_unit?: number | null;
  short_unit?: number | null;
  short_stock_source?: number | ContractShortStockSource | null;
  credit?: ContractCreditInfo | null;
  punish?: PunishRow[];
  notice?: NoticeRow[];
  disposition_level?: number | null;
  attention_flag?: number | null;
  etf_constituent?: number | null;
  trading_suspended?: number | null;
  industry_l1?: string;
  industry_l2?: string;
  fund_category?: string;
  fund_sponsor?: string;
  expense_ratio?: number | null;
  dividend_frequency?: string;
  snapshot?: SnapshotData | null;
};

export type KbarPoint = {
  ts: number | string;
  time?: string;
  open: number;
  high: number;
  low: number;
  close: number;
  volume: number;
  amount?: number;
  vwap?: number | null;
};

export type TickRow = {
  ts: number | string;
  time?: string;
  close: number;
  volume: number;
  bid_price?: number | null;
  bid_volume?: number | null;
  ask_price?: number | null;
  ask_volume?: number | null;
  tick_type?: number | string;
  session?: string | number;
};

export type TicksResponse = {
  region: string;
  code: string;
  date: string;
  offline: boolean;
  remaining_daily_quota?: number;
  items: TickRow[];
};

export type RiskRadarRow = {
  code: string;
  name?: string;
  sources?: string;
  punish_status?: string | null;
  punish?: string | null;
  punish_end_date?: string | null;
  notice_status?: string | null;
  notice?: string | null;
  trading_suspended?: number;
  margin_unit?: number | null;
  short_unit?: number | null;
  margin_loan_ratio?: number | null;
  short_margin_ratio?: number | null;
  short_stock_source?: number | null;
  risk_priority?: number;
};

export type PunishRow = {
  code: string;
  name?: string;
  start_date: string;
  end_date: string;
  announced_date?: string;
  interval?: string;
  unit_limit?: number | null;
  total_limit?: number | null;
  description?: string;
  is_held?: boolean;
  is_watched?: boolean;
};

export type NoticeRow = {
  code: string;
  name?: string;
  announced_date: string;
  close?: number | null;
  reason?: string;
  is_held?: boolean;
  is_watched?: boolean;
};

export type CreditRefreshRow = {
  code: string;
  name?: string;
  update_time?: string;
  system?: string;
  margin_unit?: number | null;
  short_unit?: number | null;
  margin_loan_ratio?: number | null;
  short_margin_ratio?: number | null;
  short_stock_source?: number | null;
  credit_synced_at?: string;
  short_synced_at?: string;
};

export type CreditRefreshResponse = {
  offline: boolean;
  credit_count: number;
  short_source_count: number;
  items: CreditRefreshRow[];
};

export type IndexIndustryGroup = {
  category: string;
  name: string;
  item_count: number;
  equal_weight_pct_chg: number;
  weighted_pct_chg: number;
  points: number;
  reference_weight_ppm: number;
  total_amount: number;
  amount_share_bps: number;
  advance_count: number;
  decline_count: number;
  unchanged_count: number;
  breadth_bps: number;
};

export type IndexComponentRow = {
  code: string;
  name?: string;
  category: string;
  price: number;
  reference: number;
  price_chg: number;
  pct_chg: number;
  points: number;
  reference_weight_ppm: number;
  total_amount: number;
  amount_share_bps: number;
  trading_status?: string;
};

export type IndexComponentsResponse = {
  index_code?: string;
  calculated_at?: string;
  industries: IndexIndustryGroup[];
  top_contributors: IndexComponentRow[];
  components: IndexComponentRow[];
};

export type StreamTarget = {
  code: string;
  region?: string;
  security_type?: string;
};

export type StreamSubscriptionRequest = {
  ticks: StreamTarget[];
  bidasks: StreamTarget[];
  odd_lots: StreamTarget[];
  kbars: StreamTarget[];
  index_streams: boolean;
  index_codes?: string[];
  scanner_signals: string[];
  scanner_exchanges?: string[];
};

export type StreamStateResponse = {
  connected: boolean;
  offline_mode?: boolean;
  active_count: number;
  active_subscriptions?: number;
  max_subscriptions: number;
  contracts: Array<{
    kind: string;
    region: string;
    security_type: string;
    code: string;
  }>;
  scanners: Array<{
    scanner: string;
    exchange: string;
  }>;
  warning?: string;
};

export type StreamEventMessage = {
  id: string;
  eventType: string;
  receivedAt: string;
  payload: Record<string, unknown>;
};

export type SqlPreset = {
  id: string;
  title?: string;
  name?: string;
  description?: string;
  sql: string;
};

export type SqlSchemaColumn = {
  name: string;
  type: string;
};

export type SqlSchemaObject = {
  name: string;
  columns: SqlSchemaColumn[];
};

export type SqlPresetsResponse = {
  duckdb_version?: string;
  presets: SqlPreset[];
  tables: Array<SqlSchemaObject | string>;
  views: Array<SqlSchemaObject | string>;
};

export type SqlQueryResponse = {
  columns: string[];
  rows: Array<Record<string, unknown> | unknown[]>;
  row_count: number;
  truncated?: boolean;
  elapsed_ms: number;
};
