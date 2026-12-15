// The UI's entry point: every view's module is loaded before any of them starts, so the
// views can use each other's functions.
import { init } from './app.js';
import { initAgents } from './agents.js';
import { installContextMenu } from './context-menu.js';
import { initSettings } from './settings.js';

installContextMenu();
void init();
void initAgents();
void initSettings();
