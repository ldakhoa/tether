// Runs before the page's own modules are evaluated (it is the demo entry's first import): the
// page's preferences go to memory, and the guards that keep the demo from trapping the scrolling
// of a page that embeds it are installed.

import { installEmbedGuards } from './embed.ts';
import { installMemoryStorage } from './storage.ts';

installMemoryStorage();
installEmbedGuards();
