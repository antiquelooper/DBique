// UI texts by area. To add an area: create `<area>.ts` exporting `en` and
// `ko: Record<keyof typeof en, string>`, then add it to this list. Keys are `<area>.<name>`.
import * as about from "./about";
import * as common from "./common";
import * as complete from "./complete";
import * as conn from "./conn";
import * as help from "./help";
import * as history from "./history";
import * as keymap from "./keymap";
import * as menus from "./menus";
import * as mongo from "./mongo";
import * as mongoshell from "./mongoshell";
import * as panels from "./panels";
import * as pgdump from "./pgdump";
import * as pgresults from "./pgresults";
import * as pgroles from "./pgroles";
import * as pgserver from "./pgserver";
import * as pgsession from "./pgsession";
import * as pgsync from "./pgsync";
import * as pgtable from "./pgtable";
import * as pgtransfer from "./pgtransfer";
import * as rediscli from "./rediscli";
import * as redismem from "./redismem";
import * as refresh from "./refresh";
import * as results from "./results";
import * as run from "./run";
import * as settings from "./settings";
import * as shell from "./shell";
import * as sqlitedb from "./sqlitedb";
import * as sqliteresults from "./sqliteresults";
import * as sqlitetable from "./sqlitetable";
import * as tabs from "./tabs";
import * as views from "./views";

export const DICTIONARIES = [
  about,
  common,
  complete,
  conn,
  help,
  history,
  keymap,
  menus,
  mongo,
  mongoshell,
  panels,
  pgdump,
  pgresults,
  pgroles,
  pgserver,
  pgsession,
  pgsync,
  pgtable,
  pgtransfer,
  rediscli,
  redismem,
  refresh,
  results,
  run,
  settings,
  shell,
  sqlitedb,
  sqlitetable,
  sqliteresults,
  tabs,
  views,
] as const;
