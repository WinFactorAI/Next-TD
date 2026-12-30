import { derived, get } from 'svelte/store';
import { locale } from '$lib/stores/locale';
import en from './en';
import zhCN from './zh-CN';

export type MessageKey = keyof typeof en;
export type MessageParams = Record<string, string | number>;

/** Interpolate `{name}` placeholders; unknown placeholders pass through so a
 *  missing param is visible in the UI instead of silently swallowed. */
function interpolate(template: string, params?: MessageParams): string {
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    name in params ? String(params[name]) : match
  );
}

export type Translate = (key: MessageKey, params?: MessageParams) => string;

function translator(dialect: 'en' | 'zh-CN'): Translate {
  const dict: Record<MessageKey, string> = dialect === 'zh-CN' ? zhCN : en;
  return (key, params) => interpolate(dict[key] ?? en[key], params);
}

/** Reactive translator: `{$t('key')}` in markup re-renders the whole UI the
 *  moment the locale flips. Pluralising keys are plain siblings — pick with a
 *  ternary at the call site (`n === 1 ? 'a.one' : 'a.other'`), no magic. */
export const t = derived(locale, ($locale) => translator($locale));

/** Snapshot translator for non-reactive modules (stores, form validation):
 *  resolves against the current locale at call time. */
export function translate(key: MessageKey, params?: MessageParams): string {
  return get(t)(key, params);
}
