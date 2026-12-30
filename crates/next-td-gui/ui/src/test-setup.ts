// Unit tests assert English labels through translate()/sessionTitle()/etc. Node
// 20.19+ exposes `navigator`, whose language follows the machine's LANG — a
// Chinese system would flip every assertion. Pin the locale, whatever the host.
import { locale } from './lib/stores/locale';

locale.set('en');
