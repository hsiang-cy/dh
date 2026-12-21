export interface ChartPalette {
  gain: string;
  gainSubtle: string;
  loss: string;
  lossSubtle: string;
  accent: string;
  textPrimary: string;
  textSecondary: string;
  border: string;
  surface: string;
}

function readToken(style: CSSStyleDeclaration, name: string, fallbackVar: string): string {
  const direct = style.getPropertyValue(name).trim();
  if (direct) {
    return direct;
  }
  const fb = style.getPropertyValue(fallbackVar).trim();
  return fb || 'currentColor';
}

export function resolveChartPalette(element?: HTMLElement | null): ChartPalette {
  const target = element || document.documentElement;
  const style = getComputedStyle(target);

  // Resolve computed RGB/hex colors through a temporary probe when CSS light-dark() is active
  const probe = (varName: string, fallbackVar: string): string => {
    const raw = readToken(style, varName, fallbackVar);
    if (!raw.includes('light-dark') && !raw.includes('var(')) {
      return raw;
    }
    const el = document.createElement('span');
    el.style.color = `var(${varName}, var(${fallbackVar}))`;
    target.appendChild(el);
    const resolved = getComputedStyle(el).color;
    target.removeChild(el);
    return resolved;
  };

  return {
    // Taiwan stock color semantics: Red = gain/up, Green = loss/down
    gain: probe('--color-data-categorical-red', '--color-text-error'),
    gainSubtle: probe('--color-data-red-2', '--color-error-subtle'),
    loss: probe('--color-data-categorical-green', '--color-text-success'),
    lossSubtle: probe('--color-data-shamrock-2', '--color-success-subtle'),
    accent: probe('--color-data-categorical-blue', '--color-accent'),
    textPrimary: probe('--color-text-primary', '--color-text-primary'),
    textSecondary: probe('--color-text-secondary', '--color-text-secondary'),
    border: probe('--color-border', '--color-border'),
    surface: probe('--color-background-card', '--color-background-surface'),
  };
}
