import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useEffect, useMemo, useRef, useState } from "react";
import type { Language } from "./config";

type Entry = { name: string; id: string; exe?: string | null };
const aliases: Record<string, string[]> = {
  "калькулятор": ["calc", "calculator"], calculator: ["calc", "калькулятор"],
  "блокнот": ["notepad"], notepad: ["блокнот"],
  "проводник": ["explorer"], "file explorer": ["explorer", "проводник"],
  "ножницы": ["snippingtool"], "snipping tool": ["snippingtool", "ножницы"],
  "командная строка": ["cmd"], "command prompt": ["cmd"],
  "диспетчер задач": ["taskmgr"], "task manager": ["taskmgr"],
  "paint": ["mspaint"], "терминал": ["wt", "terminal"], "terminal": ["wt", "терминал"],
};
const normalize = (text: string) => text.trim().toLowerCase().replaceAll("ё", "е");
function searchKeys(app: Entry) {
  const name = normalize(app.name);
  const leaf = app.id.split(/[\\/]/).pop() ?? "";
  const identity = normalize(leaf.split(/[_!]/)[0]);
  const exe = normalize(app.exe ?? "");
  const extra = Object.hasOwn(aliases, name) ? aliases[name] : [];
  return [name, exe, exe.replace(/\.exe$/, ""), identity, ...extra].filter(Boolean);
}
function matchScore(keys: string[], term: string) {
  const stem = term.replace(/\.exe$/, "");
  if (keys[0] === term) return 0;
  if (keys.includes(term) || (stem && keys.includes(stem))) return 1;
  if (keys[0].startsWith(term)) return 2;
  if (keys.some(key => key.startsWith(term))) return 3;
  return keys.some(key => key.includes(term)) ? 4 : Infinity;
}

const paths = {
  search: "M20 20l-5-5 M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0",
  clear: "M6 6l12 12M18 6L6 18",
  pin: "M14 3l7 7-3 1-4 4-1 5-9-9 5-1 4-4zM8.5 15.5L3 21",
  unpin: "M3 3l18 18M9 10l-5 1 9 9 1-4M13 6l1-3 7 7-3 1-1.5 1.5M8.5 15.5L3 21",
  back: "M15 5l-7 7 7 7", next: "M9 5l7 7-7 7",
  windows: "M3 3h7.5v7.5H3zM13.5 3H21v7.5h-7.5zM3 13.5h7.5V21H3zM13.5 13.5H21V21h-7.5z",
  settings: "M3 7h3m4 0h11M3 17h11m4 0h3M10 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0M18 17a2 2 0 1 1-4 0 2 2 0 1 1 4 0",
  power: "M12 2v9M6.5 5a9 9 0 1 0 11 0",
};
function Glyph({ name }: { name: keyof typeof paths }) {
  return <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={paths[name]} /></svg>;
}
function viewport() {
  return { width: window.innerWidth || 780, height: window.innerHeight || 620 };
}

const icons = new Map<string, Promise<string | null>>();
const observedIcons = new WeakMap<Element, (visible: boolean) => void>();
const iconObservers = new WeakMap<Element, IntersectionObserver>();
const ICON_CACHE_SIZE = 96;
const CATALOG_REFRESH_MS = 10_000;
const CATALOG_READY_WAIT_MS = 1000;
const FAVORITES = "muelle.start.favorites";

function requestIcon(id: string) {
  let request = icons.get(id);
  icons.delete(id);
  if (!request) {
    const pending = invoke<string | null>("start_icon", { id }).catch(() => null).then((icon) => {
      if (!icon && icons.get(id) === pending) icons.delete(id);
      return icon;
    });
    request = pending;
  }
  icons.set(id, request);
  if (icons.size > ICON_CACHE_SIZE) {
    const oldest = icons.keys().next();
    if (!oldest.done) icons.delete(oldest.value);
  }
  return request;
}

function loadFavorites(): string[] | null {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(FAVORITES) ?? "null");
    return Array.isArray(saved) ? saved.filter((id): id is string => typeof id === "string") : null;
  } catch {
    return null;
  }
}

function AppIcon({ entry, grid }: { entry: Entry; grid: React.RefObject<HTMLDivElement | null> }) {
  const target = useRef<HTMLSpanElement>(null);
  const [icon, setIcon] = useState<string | null>(null);

  useEffect(() => {
    const node = target.current;
    const scrollRoot = grid.current;
    if (!node || !scrollRoot) return;
    let observer = iconObservers.get(scrollRoot);
    if (!observer) {
      // Using the scroll container as the root lets the margin reach icons
      // outside its viewport before scrolling brings them into view.
      observer = new IntersectionObserver((items) => {
        for (const item of items) observedIcons.get(item.target)?.(item.isIntersecting);
      }, { root: scrollRoot, rootMargin: "96px 0px" });
      iconObservers.set(scrollRoot, observer);
    }
    let visible = false;
    observedIcons.set(node, (inView) => {
      if (visible === inView) return;
      visible = inView;
      if (inView) {
        void requestIcon(entry.id).then((src) => { if (visible) setIcon(src); });
      } else {
        setIcon(null);
      }
    });
    observer.observe(node);
    return () => {
      visible = false;
      observer.unobserve(node);
      observedIcons.delete(node);
    };
  }, [entry.id, grid]);

  return <span ref={target} className="start-panel-icon">
    {icon ? <img src={icon} alt="" draggable={false} /> : entry.name.slice(0, 1)}
  </span>;
}

export function StartPanel() {
  const search = useRef<HTMLInputElement>(null);
  const grid = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState("");
  const [apps, setApps] = useState<Entry[] | null>(null);
  const [catalogFailed, setCatalogFailed] = useState(false);
  const [catalogWaitExpired, setCatalogWaitExpired] = useState(false);
  const [error, setError] = useState("");
  const [iconSize, setIconSize] = useState(56);
  const [pinned, setPinned] = useState<string[]>([]);
  const [favorites, setFavorites] = useState(loadFavorites);
  const [appMenu, setAppMenu] = useState<{ entry: Entry; x: number; y: number } | null>(null);
  const [profile, setProfile] = useState("");
  const [section, setSection] = useState<"profile" | "power" | null>(null);
  const [confirm, setConfirm] = useState<{ action: string; label: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const pendingLaunch = useRef<symbol | null>(null);
  const readySent = useRef(false);
  const catalogPending = useRef<Promise<void> | null>(null);
  const refreshAt = useRef(0);
  const [language, setLanguage] = useState<Language>("auto");
  const russian = language === "ru"
    || (language === "auto" && /^ru(?:[-_]|$)/i.test(navigator.language));
  const label = (ru: string, en: string) => russian ? ru : en;
  const hide = () => invoke("hide_start_panel");
  const loadSize = () => {
    void invoke<{ startPanelIconSize?: number; pinned: string[]; language: Language }>("get_config").then((config) => {
      setIconSize(Math.max(40, Math.min(72, config.startPanelIconSize ?? 56)));
      setPinned(config.pinned);
      setLanguage(config.language);
    }).catch(() => {});
  };

  useEffect(() => {
    let active = true;
    const refresh = () => {
      if (catalogPending.current || Date.now() < refreshAt.current) return;
      catalogPending.current = invoke<Entry[]>("start_apps")
        .then((list) => {
          refreshAt.current = Date.now() + CATALOG_REFRESH_MS;
          setCatalogFailed(false);
          setApps((prior) => prior?.length === list.length
            && prior.every((app, index) => app.id === list[index].id && app.name === list[index].name && app.exe === list[index].exe)
            ? prior : list);
        })
        .catch(() => setCatalogFailed(true))
        .finally(() => { catalogPending.current = null; });
    };
    refresh();
    loadSize();
    void invoke<string>("start_profile_name").then((name) => { if (active) setProfile(name); }).catch(() => {});
    const focus = () => { refresh(); loadSize(); search.current?.focus(); };
    const dismissal = getCurrentWebviewWindow().listen("start-panel-hidden", resetPanel).catch(() => undefined);
    window.addEventListener("focus", focus);
    return () => {
      active = false;
      window.removeEventListener("focus", focus);
      void dismissal.then((stop) => stop?.());
    };
  }, []);

  const catalogReady = apps !== null || catalogFailed;
  useEffect(() => {
    if (catalogReady) return;
    const timeout = window.setTimeout(() => setCatalogWaitExpired(true), CATALOG_READY_WAIT_MS);
    return () => window.clearTimeout(timeout);
  }, [catalogReady]);

  const canShow = catalogReady || catalogWaitExpired;
  useEffect(() => {
    if (!canShow || readySent.current) return;
    let active = true;
    let retries = 0;
    let retry: ReturnType<typeof setTimeout> | undefined;
    function notify() {
      void invoke("start_panel_ready").then(() => { readySent.current = true; })
        .catch(() => { if (active && retries++ < 4) retry = setTimeout(notify, 250); });
    }
    notify();
    return () => { active = false; clearTimeout(retry); };
  }, [canShow]);

  const term = normalize(query);
  const selected = favorites ?? pinned;
  const rank = useMemo(() => new Map(selected.map((id, index) => [id.toLowerCase(), index])), [selected]);
  const indexed = useMemo(() => apps?.map(app => ({ ...app, keys: searchKeys(app) })) ?? [], [apps]);
  const { saved, catalog } = useMemo(() => {
    const order = (app: Entry) => rank.get(app.id.toLowerCase()) ?? Infinity;
    const saved = indexed.filter(app => rank.has(app.id.toLowerCase())).sort((a,b) => order(a)-order(b));
    const catalog = term ? indexed.map(app => ({app, score: matchScore(app.keys, term)}))
      .filter(item => Number.isFinite(item.score))
      .sort((a,b) => a.score-b.score || order(a.app)-order(b.app)).map(item => item.app)
      : indexed.filter(app => !rank.has(app.id.toLowerCase()));
    return { saved, catalog };
  }, [indexed, rank, term]);
  const [{ width, height }, setViewport] = useState(viewport);
  const [pinPage, setPinPage] = useState(0);
  const [listPage, setListPage] = useState(0);
  const menuOrigin = useRef<HTMLButtonElement | null>(null);
  const wheelAt = useRef(0);
  const compact = height < 450;
  const displaySize = compact ? Math.min(iconSize, 48) : iconSize;
  const pinCols = Math.max(2, Math.floor((width - 48) / Math.max(104, displaySize + 44)));
  const listCols = width >= 700 ? 3 : width >= 450 ? 2 : 1;
  const showPins = !term && saved.length > 0;
  const pinHeight = displaySize + 54;
  const room = height - (compact ? 112 : 166) - (error ? 36 : 0);
  const headers = compact ? 74 : 96;
  const pinRows = showPins ? Math.min(Math.ceil(saved.length / pinCols),
    Math.max(1, Math.min(2, Math.floor((room - headers - 60) / pinHeight)))) : 0;
  const listRoom = room - (showPins ? headers + pinHeight * pinRows : compact ? 34 : 42);
  const listRows = Math.max(1, Math.floor(listRoom / 60));
  const pinSize = pinCols * Math.max(1, pinRows);
  const listSize = listCols * listRows;
  const pageIndex = (page: number, length: number, size: number) =>
    Math.min(page, Math.max(0, Math.ceil(length / size) - 1));
  const currentPins = pageIndex(pinPage, saved.length, pinSize);
  const currentList = pageIndex(listPage, catalog.length, listSize);
  useEffect(() => {
    const resize = () => { setViewport(viewport()); setAppMenu(null); };
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  useEffect(() => {
    // After a popover unmounts, focus can fall back to body. Escape must
    // still work there, including when Start has been kept warm.
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing) return;
      event.preventDefault();
      if (event.repeat) return;
      if (appMenu) {
        setAppMenu(null);
        (menuOrigin.current?.isConnected ? menuOrigin.current : search.current)?.focus();
      } else if (confirm) {
        setConfirm(null);
        requestAnimationFrame(() => document.querySelector<HTMLButtonElement>(".start-panel-actions button")?.focus());
      } else if (section) {
        setSection(null);
        document.querySelector<HTMLButtonElement>(".start-panel-footer [aria-expanded=true]")?.focus();
      } else closePanel();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [appMenu, confirm, section]);

  function toggleFavorite(id: string) {
    const key = id.toLowerCase();
    const next = rank.has(key) ? selected.filter((item) => item.toLowerCase() !== key) : [...selected, id];
    try {
      localStorage.setItem(FAVORITES, JSON.stringify(next));
      setFavorites(next);
    } catch {
      setError(label("Не удалось сохранить избранное", "Couldn't save favorites"));
    }
  }

  function resetPanel() {
    pendingLaunch.current = null;
    setPinPage(0);
    setListPage(0);
    if (grid.current) grid.current.scrollTop = 0;
    setQuery("");
    setConfirm(null);
    setSection(null);
    setAppMenu(null);
    setError("");
  }

  function closePanel() {
    resetPanel();
    void hide();
  }
  async function launch(entry: Entry) {
    if (pendingLaunch.current) return;
    const attempt = Symbol();
    pendingLaunch.current = attempt;
    setError("");
    try {
      await invoke("launch_start_app", { id: entry.id });
      if (pendingLaunch.current !== attempt) return;
      setQuery("");
      await hide();
    } catch {
      if (pendingLaunch.current === attempt) {
        setError(russian ? "Не удалось открыть приложение" : "Couldn't open the app");
      }
    } finally {
      if (pendingLaunch.current === attempt) pendingLaunch.current = null;
    }
  }

  async function systemAction(action: string) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await invoke("start_system_action", { action });
      setConfirm(null);
      setSection(null);
      setQuery("");
      await hide();
    } catch (failure) {
      const message = label("Не удалось выполнить действие", "Couldn't complete the action");
      setError(typeof failure === "string" && failure ? `${message} — ${failure}` : message);
    } finally {
      setBusy(false);
    }
  }

  function group(isPins: boolean) {
    const entries = isPins ? saved : catalog;
    const page = isPins ? currentPins : currentList;
    const count = isPins ? pinSize : listSize;
    const columns = isPins ? pinCols : listCols;
    const pages = Math.ceil(entries.length / count);
    const title = isPins ? label("Закреплённые", "Pinned") : term ? label("Результаты поиска", "Search results") : label("Все приложения", "All apps");
    const turn = (delta: number, focus = false) => {
      if (page + delta < 0 || page + delta >= pages) return;
      (isPins ? setPinPage : setListPage)(page + delta);
      if (focus) requestAnimationFrame(() => grid.current?.querySelector<HTMLButtonElement>(
        (isPins ? ".start-pins" : ".start-catalog") + " .start-panel-launch")?.focus());
    };
    return <section className={isPins ? "start-pins" : "start-catalog"} aria-label={title}
      onWheel={event => {
        if (pages <= 1 || Math.abs(event.deltaY) < 4 || grid.current && grid.current.scrollHeight > grid.current.clientHeight) return;
        if (Date.now() - wheelAt.current < 250) return;
        wheelAt.current = Date.now();
        turn(Math.sign(event.deltaY));
      }}
      onKeyDown={event => {
        if (event.key === "PageDown" || event.key === "PageUp") {
          event.preventDefault();
          turn(event.key === "PageDown" ? 1 : -1, true);
        }
      }}>
      <header>
        <h2>{title}</h2>
        {term && <span>{entries.length}</span>}
        {pages > 1 && <div className="start-pages">
          <span aria-live="polite">{page + 1} / {pages}</span>
          <button aria-label={label("Назад", "Previous")} disabled={!page} onClick={() => turn(-1)}><Glyph name="back" /></button>
          <button aria-label={label("Далее", "Next")} disabled={page + 1 === pages} onClick={() => turn(1)}><Glyph name="next" /></button>
        </div>}
      </header>
      <div className="start-items" style={{gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`}}>
        {entries.slice(page * count, (page + 1) * count).map((entry,index) => {
          const favorite = rank.has(entry.id.toLowerCase());
          const pinLabel = favorite ? label("Открепить", "Unpin") : label("Закрепить", "Pin");
          return <div className="start-panel-entry" key={entry.id}>
            <button className="start-panel-launch" type="button" title={entry.name}
              data-first={!!term && !page && !index} aria-haspopup="true"
              onKeyDown={event => {
                const step: Record<string, number> = { ArrowUp: -columns, ArrowDown: columns, ArrowLeft: -1, ArrowRight: 1 };
                if (!Object.hasOwn(step, event.key)) return;
                event.preventDefault();
                const buttons = grid.current?.querySelectorAll<HTMLButtonElement>(".start-panel-launch");
                if (!buttons) return;
                const target = Array.from(buttons).indexOf(event.currentTarget) + step[event.key];
                if (target < 0) search.current?.focus();
                else if (buttons[target]) buttons[target].focus();
                else if (page + 1 < pages) turn(1, true);
              }}
              onContextMenu={event => {
                event.preventDefault();
                menuOrigin.current = event.currentTarget;
                const rect = event.currentTarget.getBoundingClientRect();
                setSection(null);
                setConfirm(null);
                setAppMenu({ entry, x: Math.min(event.clientX || rect.left, width - 212),
                  y: Math.min(event.clientY || rect.bottom, height - 66) });
              }}
              onClick={() => void launch(entry)}>
              <AppIcon entry={entry} grid={grid} />
              <span className="start-panel-name">{entry.name}</span>
            </button>
            <button className="start-panel-quick-pin" type="button" title={pinLabel}
              aria-label={`${pinLabel}: ${entry.name}`} aria-pressed={favorite}
              onClick={() => { toggleFavorite(entry.id); search.current?.focus(); }}>
              <Glyph name={favorite ? "unpin" : "pin"} />
            </button>
          </div>;
        })}
      </div>
    </section>;
  }

  return <main className="start-panel" lang={russian ? "ru" : "en"}
    style={{ "--start-icon-size": `${displaySize}px`, "--list-height": `${Math.min(76,Math.max(60,Math.floor(listRoom/listRows)))}px` } as React.CSSProperties}
    onClick={event => {
      const target = event.target as HTMLElement;
      if (!target.closest(".start-panel-app-menu")) setAppMenu(null);
      if (!target.closest(".start-panel-footer")) { setSection(null); setConfirm(null); }
      if (!target.closest("button, .start-search, .start-panel-actions, .start-panel-app-menu, header") && !appMenu && !section) closePanel();
    }}>
    <div className="start-search">
      <Glyph name="search" />
      <input ref={search} autoFocus type="search" autoComplete="off" spellCheck={false}
        aria-label={label("Поиск приложений", "Search apps")}
        placeholder={label("Найти приложение", "Search apps")}
        value={query}
        onChange={event => { setQuery(event.target.value); setListPage(0); setError(""); if (grid.current) grid.current.scrollTop = 0; }}
        onKeyDown={event => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "ArrowDown") {
            event.preventDefault();
            grid.current?.querySelector<HTMLButtonElement>(".start-panel-launch")?.focus();
          }
          if (event.key === "Enter") {
            const first = showPins ? saved[currentPins * pinSize] : catalog[currentList * listSize];
            if (first) void launch(first);
          }
        }} />
      {query ? <button aria-label={label("Очистить поиск", "Clear search")} onClick={() => {
        setQuery(""); setListPage(0); search.current?.focus();
      }}><Glyph name="clear" /></button> : <kbd>Esc</kbd>}
    </div>
    {error && <p role="alert">{error}</p>}
    <div ref={grid} className="start-panel-grid">
      {catalogWaitExpired && !catalogReady && <p role="status">{label("Загружаем приложения…", "Loading apps…")}</p>}
      {catalogFailed && apps === null && <p role="status">{label("Не удалось загрузить приложения", "Couldn't load apps")}</p>}
      {showPins && group(true)}
      {catalog.length > 0 && group(false)}
      {apps && !showPins && !catalog.length && <div className="start-empty" role="status">
        <Glyph name="search" />
        <h2>{label("Ничего не найдено", "No matches")}</h2>
        <span>{label("Попробуйте другое название или имя файла .exe", "Try another app name or an .exe filename")}</span>
        {query && <button onClick={() => { setQuery(""); setListPage(0); search.current?.focus(); }}>
          {label("Показать приложения", "Show apps")}</button>}
      </div>}
    </div>
    {appMenu && <div className="start-panel-app-menu" style={{ left: appMenu.x, top: appMenu.y }}>
      <button type="button" autoFocus onClick={() => { toggleFavorite(appMenu.entry.id); setAppMenu(null); search.current?.focus(); }}>
        {rank.has(appMenu.entry.id.toLowerCase())
          ? label("Открепить", "Unpin")
          : label("Закрепить", "Pin")}
      </button>
    </div>}
    <footer className="start-panel-footer">
      <button type="button" className="start-panel-profile" aria-expanded={section === "profile"}
        onClick={() => { setSection(section === "profile" ? null : "profile"); setConfirm(null); }}>
        <span aria-hidden="true">{profile.slice(0, 1).toUpperCase() || "•"}</span>
        {profile || label("Профиль", "Profile")}
      </button>
      <button type="button" title={label("Параметры Windows", "Windows Settings")} onClick={() => void systemAction("windows-settings")}>
        <Glyph name="windows" /> <span>{label("Параметры Windows", "Windows Settings")}</span>
      </button>
      <button type="button" title={label("Настройки Muelle", "Muelle Settings")} onClick={() => void systemAction("settings")}><Glyph name="settings" /><span>{label("Настройки Muelle", "Muelle Settings")}</span></button>
      <button type="button" title={label("Питание", "Power")} aria-expanded={section === "power"}
        onClick={() => { setSection(section === "power" ? null : "power"); setConfirm(null); }}>
        <Glyph name="power" /><span>{label("Питание", "Power")}</span>
      </button>
      {section && <div className="start-panel-actions" role="group"
        aria-label={section === "profile" ? label("Профиль", "Profile") : label("Питание", "Power")}>
        {confirm ? <>
          <strong>{confirm.label}?</strong>
          <div className="start-panel-confirm">
            <button type="button" autoFocus onClick={() => setConfirm(null)} disabled={busy}>{label("Отмена", "Cancel")}</button>
            <button type="button" onClick={() => void systemAction(confirm.action)} disabled={busy}>{confirm.label}</button>
          </div>
        </> : section === "profile" ? <>
          <button type="button" onClick={() => void systemAction("profile")}>{label("Учётная запись Windows", "Windows account")}</button>
          <button type="button" onClick={() => void systemAction("lock")}>{label("Заблокировать", "Lock")}</button>
          <button type="button" onClick={() => setConfirm({ action: "sign-out", label: label("Выйти из системы", "Sign out") })}>{label("Выйти из системы", "Sign out")}</button>
        </> : <>
          <button type="button" onClick={() => void systemAction("sleep")}>{label("Спящий режим", "Sleep")}</button>
          <button type="button" onClick={() => setConfirm({ action: "shutdown", label: label("Выключить компьютер", "Shut down") })}>{label("Выключить компьютер", "Shut down")}</button>
          <button type="button" onClick={() => setConfirm({ action: "restart", label: label("Перезагрузить", "Restart") })}>{label("Перезагрузить", "Restart")}</button>
        </>}
      </div>}
    </footer>
  </main>;
}
