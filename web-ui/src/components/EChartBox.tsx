import { useEffect, useRef } from 'react';
import * as echarts from 'echarts';
import type { ECharts, EChartsOption } from 'echarts';
import { VStack } from '@astryxdesign/core/VStack';
import { resolveChartPalette, type ChartPalette } from '../lib/themeColors';

interface EChartBoxProps {
  buildOption: (palette: ChartPalette) => EChartsOption;
  height?: number;
  themeKey?: string;
}

export function EChartBox({ buildOption, height = 320, themeKey = 'system' }: EChartBoxProps) {
  const containerRef = useRef<HTMLElement | null>(null);
  const chartRef = useRef<ECharts | null>(null);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) {
      return;
    }
    const chart = echarts.init(el);
    chartRef.current = chart;

    const ro = new ResizeObserver(() => {
      chart.resize();
    });
    ro.observe(el);

    return () => {
      ro.disconnect();
      chart.dispose();
      chartRef.current = null;
    };
  }, []);

  useEffect(() => {
    const el = containerRef.current;
    const chart = chartRef.current;
    if (!el || !chart) {
      return;
    }
    const raf = requestAnimationFrame(() => {
      const palette = resolveChartPalette(el);
      const option = buildOption(palette);
      chart.setOption(option, { notMerge: true });
    });
    return () => cancelAnimationFrame(raf);
  }, [buildOption, themeKey]);

  return <VStack ref={containerRef} width="100%" height={height} />;
}
