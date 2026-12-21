import { useEffect, useRef } from 'react';
import {
  CandlestickSeries,
  ColorType,
  CrosshairMode,
  HistogramSeries,
  LineSeries,
  createChart,
  type UTCTimestamp,
} from 'lightweight-charts';
import { VStack } from '@astryxdesign/core/VStack';
import type { KbarPoint } from '../lib/types';
import { resolveChartPalette } from '../lib/themeColors';

interface CandlestickChartProps {
  data: KbarPoint[];
  height?: number;
  themeKey?: string;
  showMa?: boolean;
}

function toTimestamp(ts: number | string): UTCTimestamp {
  if (typeof ts === 'string') {
    const parsed = Date.parse(ts);
    return Math.floor((Number.isNaN(parsed) ? 0 : parsed) / 1000) as UTCTimestamp;
  }
  if (ts > 1e15) {
    return Math.floor(ts / 1e9) as UTCTimestamp;
  }
  if (ts > 1e12) {
    return Math.floor(ts / 1e3) as UTCTimestamp;
  }
  return Math.floor(ts) as UTCTimestamp;
}

function computeSma(
  sorted: Array<{ time: UTCTimestamp; close: number }>,
  period: number,
): Array<{ time: UTCTimestamp; value: number }> {
  const result: Array<{ time: UTCTimestamp; value: number }> = [];
  let sum = 0;
  for (let i = 0; i < sorted.length; i += 1) {
    sum += sorted[i].close;
    if (i >= period) {
      sum -= sorted[i - period].close;
    }
    if (i >= period - 1) {
      result.push({ time: sorted[i].time, value: Number((sum / period).toFixed(2)) });
    }
  }
  return result;
}

export function CandlestickChart({
  data,
  height = 400,
  themeKey = 'system',
  showMa = true,
}: CandlestickChartProps) {
  const containerRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) {
      return;
    }

    const palette = resolveChartPalette(el);
    const chart = createChart(el, {
      width: el.clientWidth || 720,
      height,
      layout: {
        background: { type: ColorType.Solid, color: 'transparent' },
        textColor: palette.textSecondary,
        attributionLogo: false,
      },
      grid: {
        vertLines: { color: palette.border },
        horzLines: { color: palette.border },
      },
      crosshair: {
        mode: CrosshairMode.Normal,
      },
      rightPriceScale: {
        borderColor: palette.border,
      },
      timeScale: {
        borderColor: palette.border,
        timeVisible: true,
        secondsVisible: false,
      },
    });

    // Taiwan stock color semantics: Red = up/gain, Green = down/loss
    const candleSeries = chart.addSeries(CandlestickSeries, {
      upColor: palette.gain,
      downColor: palette.loss,
      borderUpColor: palette.gain,
      borderDownColor: palette.loss,
      wickUpColor: palette.gain,
      wickDownColor: palette.loss,
    });

    const volumeSeries = chart.addSeries(HistogramSeries, {
      priceFormat: { type: 'volume' },
      priceScaleId: '',
    });
    volumeSeries.priceScale().applyOptions({
      scaleMargins: { top: 0.78, bottom: 0 },
    });

    const seen = new Set<number>();
    const normalized = data
      .map((pt) => ({
        time: toTimestamp(pt.ts),
        open: pt.open,
        high: pt.high,
        low: pt.low,
        close: pt.close,
        volume: pt.volume,
      }))
      .sort((a, b) => a.time - b.time)
      .filter((pt) => {
        if (seen.has(pt.time)) {
          return false;
        }
        seen.add(pt.time);
        return true;
      });

    candleSeries.setData(
      normalized.map((d) => ({
        time: d.time,
        open: d.open,
        high: d.high,
        low: d.low,
        close: d.close,
      })),
    );

    volumeSeries.setData(
      normalized.map((d) => ({
        time: d.time,
        value: d.volume,
        color: d.close >= d.open ? palette.gainSubtle : palette.lossSubtle,
      })),
    );

    if (showMa && normalized.length >= 5) {
      const ma5 = chart.addSeries(LineSeries, {
        color: palette.accent,
        lineWidth: 1,
        priceLineVisible: false,
      });
      ma5.setData(computeSma(normalized, 5));
    }

    if (showMa && normalized.length >= 20) {
      const ma20 = chart.addSeries(LineSeries, {
        color: palette.textSecondary,
        lineWidth: 1,
        priceLineVisible: false,
      });
      ma20.setData(computeSma(normalized, 20));
    }

    chart.timeScale().fitContent();

    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const w = Math.floor(entry.contentRect.width);
        if (w > 0) {
          chart.applyOptions({ width: w, height });
        }
      }
    });
    ro.observe(el);

    return () => {
      ro.disconnect();
      chart.remove();
    };
  }, [data, height, themeKey, showMa]);

  return <VStack ref={containerRef} width="100%" height={height} />;
}
