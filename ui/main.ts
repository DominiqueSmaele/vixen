// The UI's entry point: every view's module is loaded before any of them starts, so the
// views can use each other's functions.
import { initActions } from './actions.ts';
import { init } from './app.ts';
import { initAgents } from './agents.ts';
import { initBrowser } from './browse.ts';
import { initClaudeAccounts } from './claude-accounts.ts';
import { initCommands } from './commands.ts';
import { initDatabases } from './databases.ts';
import { installContextMenu } from './context-menu.ts';
import { installErrorReports } from './error-reports.ts';
import { installImagePreview } from './image-preview.ts';
import { initPalette } from './palette.ts';
import { initScreenshots } from './screenshot.ts';
import { installSelectMenus } from './select-menu.ts';
import { initSettings } from './settings.ts';
import { initSetup } from './setup.ts';
import { initTerminals } from './terminal.ts';
import { initUpdates } from './updates.ts';
import { initWebhooks } from './webhooks.ts';

installErrorReports();
installContextMenu();
installImagePreview();
installSelectMenus();
initScreenshots();
void init();
void initAgents();
void initSettings();
void initSetup();
initPalette();
void initTerminals();
void initActions();
void initUpdates();
void initWebhooks();
initDatabases();
initCommands();
initBrowser();
void initClaudeAccounts();
