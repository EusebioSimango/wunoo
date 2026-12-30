import { i18n } from '@kit.LocalizationKit';
import { WORDS } from './Words';

const own: Record<string, string> | undefined = WORDS[i18n.System.getSystemLanguage().substring(0, 2)];

/** The text in the language of the device, with what belongs in its gaps. */
export function say(text: string, ...gaps: string[]): string {
  let out = own?.[text] ?? text;
  for (const g of gaps) {
    out = out.replace('{}', () => g);
  }
  return out;
}
