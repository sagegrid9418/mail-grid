import { t as translate, currentLanguage, number, plural } from './i18n';
import { errorMessage } from './errors';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { LinkedText, messagePreview } from './EmailContent';
import { MailInspector } from './MailInspector';
import { McpPanel } from './McpPanel';
import { ThemedSelect } from './ThemedSelect';
import { FRAMEWORKS, frameworkConfig, type FrameworkId } from './connection';
import {
  AlertCircle,
  ArrowDownToLine,
  ArrowLeft,
  Bot,
  Check,
  ChevronDown,
  CircleHelp,
  Code2,
  Copy,
  FileText,
  Inbox,
  Mail,
  MailOpen,
  MailPlus,
  Moon,
  Palette,
  PanelLeft,
  Plus,
  RefreshCw,
  Search,
  Send,
  Settings2,
  ShieldCheck,
  Sun,
  Trash2,
  Undo2,
  X,
} from 'lucide-react';
import { AccountTree, UnreadCount } from './AccountTree';
import { SettingsPanel, RestartPrompt } from './SettingsPanel';
import { UpdatesPanel } from './UpdatesPanel';
import type { UpdateSnapshot } from '../desktop/updates';
import { AccountManager, ChangePassword, ConnectionSettings } from './AccountTools';
import type { Account, Attachment, MessageDetail, MessageSummary, Settings, Status, SidebarState, UnreadCounts } from './types';

type Modal = 'account' | 'compose' | 'settings' | 'connection' | 'password' | 'accounts' | 'changePassword' | null;
type ViewTab = 'html' | 'text' | 'headers' | 'raw';
type UiStyle = 'modern' | 'glass';
type AccentId = 'indigo' | 'cyan' | 'emerald' | 'violet' | 'amber' | 'rose';

const ACCENTS: { id: AccentId; label: string; hex: string }[] = [
  { id: 'indigo', label: 'Indigo', hex: '#6366f1' },
  { id: 'cyan', label: 'Cyan', hex: '#06b6d4' },
  { id: 'emerald', label: 'Emerald', hex: '#10b981' },
  { id: 'violet', label: 'Violet', hex: '#8b5cf6' },
  { id: 'amber', label: 'Amber', hex: '#f59e0b' },
  { id: 'rose', label: 'Rose', hex: '#f43f5e' },
];

const request = <T,>(method: string, params?: unknown) => window.mailgrid.request<T>(method, params);

const dateLabel = (timestamp: number) => {
  const date = new Date(timestamp * 1000);
  const now = new Date();
  return date.toDateString() === now.toDateString()
    ? date.toLocaleTimeString(currentLanguage(), { hour: 'numeric', minute: '2-digit' })
    : date.toLocaleDateString(currentLanguage(), { month: 'short', day: 'numeric' });
};

const formatSize = (size: number) =>
  size < 1024
    ? `${number(size)} B`
    : size < 1048576
      ? `${number(Math.round(size / 1024))} KB`
      : `${new Intl.NumberFormat(currentLanguage(), { maximumFractionDigits: 1 }).format(size / 1048576)} MB`;

function runSmoothTransition(originEvent: React.MouseEvent | null, apply: () => void) {
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  const doc = document as Document & {
    startViewTransition?: (cb: () => void) => { ready: Promise<void> };
  };
  if (reduced || typeof doc.startViewTransition !== 'function') {
    apply();
    return;
  }
  const x = originEvent?.clientX || window.innerWidth * 0.85;
  const y = originEvent?.clientY || 28;
  const endRadius = Math.hypot(Math.max(x, window.innerWidth - x), Math.max(y, window.innerHeight - y));
  const transition = doc.startViewTransition(() => {
    apply();
  });
  void transition.ready
    .then(() => {
      document.documentElement.animate(
        { clipPath: [`circle(0px at ${x}px ${y}px)`, `circle(${endRadius}px at ${x}px ${y}px)`] },
        { duration: 520, easing: 'cubic-bezier(0.22, 1, 0.36, 1)', pseudoElement: '::view-transition-new(root)' },
      );
    })
    .catch(() => {});
}

function App() {
  const [status, setStatus] = useState<Status | null>(null);
  const [error, setError] = useState('');
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [selected, setSelected] = useState('catchall');
  const [folder, setFolder] = useState('INBOX');
  const [folderRevision, setFolderRevision] = useState(0);
  const [expandedAccounts, setExpandedAccounts] = useState<Record<string, boolean>>({});
  const expandedRef = useRef<Record<string, boolean>>({});
  const [sidebarReady, setSidebarReady] = useState(false);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [unread, setUnread] = useState<UnreadCounts>({ total: 0, accounts: {} });
  const handleTreeError = useCallback((cause: unknown) => setError(errorMessage(cause)), []);
  const [messages, setMessages] = useState<MessageSummary[]>([]);
  const [activeUID, setActiveUID] = useState<number | null>(null);
  const [detail, setDetail] = useState<MessageDetail | null>(null);
  const [checkedUIDs, setCheckedUIDs] = useState<Set<number>>(new Set());
  const [allMatching, setAllMatching] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);
  const [incoming, setIncoming] = useState<{ account: string; from: string; subject: string } | null>(null);
  const incomingTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const listPanel = useRef<HTMLElement | null>(null);
  const previewIframeRef = useRef<HTMLIFrameElement | null>(null);
  const [query, setQuery] = useState('');
  const [busy, setBusy] = useState(false);
  const [modal, setModal] = useState<Modal>(null);
  const [tab, setTab] = useState<ViewTab>('html');
  const [inspectOpen, setInspectOpen] = useState(false);
  const [inspectTargetId, setInspectTargetId] = useState<string | null>(null);
  const [mailCtxMenu, setMailCtxMenu] = useState<{
    x: number;
    y: number;
    nodeId: string | null;
    tag: string;
    outerHTML: string;
    text: string;
    href: string;
    imgSrc: string;
  } | null>(null);
  const [previewViewport, setPreviewViewport] = useState<'desktop' | 'mobile'>('desktop');
  const [framework, setFramework] = useState<FrameworkId>('laravel');
  const [quickCopied, setQuickCopied] = useState('');
  const [newAddress, setNewAddress] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [connectionAddress, setConnectionAddress] = useState('');
  const [editingAccount, setEditingAccount] = useState('');
  const [revealed, setRevealed] = useState<{ address: string; password: string } | null>(null);
  const [composeFrom, setComposeFrom] = useState('');
  const [composeTo, setComposeTo] = useState('');
  const [composeSubject, setComposeSubject] = useState('');
  const [composeText, setComposeText] = useState('');
  const [settings, setSettings] = useState<Settings>({
    ports: { smtp: 1025, imap: 1143, pop3: 1110 },
    retentionDays: 0,
    startAtLogin: true,
    notificationsEnabled: true,
    theme: 'system',
  });
  const [notificationsEnabled, setNotificationsEnabled] = useState(true);
  const [notice, setNotice] = useState('');
  const [copied, setCopied] = useState('');
  const copyTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [savedTheme, setSavedTheme] = useState<Settings['theme']>('system');
  const [uiStyle, setUiStyle] = useState<UiStyle>('modern');
  const [accent, setAccent] = useState<AccentId>('indigo');
  const [appearancePopover, setAppearancePopover] = useState(false);
  const [systemDark, setSystemDark] = useState(() => matchMedia('(prefers-color-scheme: dark)').matches);
  const [restartTarget, setRestartTarget] = useState<'service' | 'app' | null>(null);
  const [appRestartPending, setAppRestartPending] = useState(false);
  const [updates, setUpdates] = useState<UpdateSnapshot | null>(null);
  const [showUpdates, setShowUpdates] = useState(false);
  const [showMcp, setShowMcp] = useState(false);

  const themeChoice = modal === 'settings' ? settings.theme : savedTheme;
  const dark = themeChoice === 'dark' || (themeChoice === 'system' && systemDark);

  const previewMeta = useMemo(
    () =>
      detail
        ? messagePreview(detail.html, detail.text, dark, {
            account: selected,
            folder,
            uid: detail.uid,
            inspectMode: tab === 'html',
          })
        : null,
    [detail, dark, selected, folder, tab],
  );

  // Listen for right-click context menu events from the sandboxed HTML email iframe
  useEffect(() => {
    const onIframeMsg = (event: MessageEvent) => {
      if (event.source !== previewIframeRef.current?.contentWindow) return;
      const msg = event.data as {
        type?: string;
        nodeId?: string;
        tag?: string;
        outerHTML?: string;
        text?: string;
        href?: string;
        imgSrc?: string;
        clientX?: number;
        clientY?: number;
      };
      if (msg?.type === 'mg-iframe-click') {
        setMailCtxMenu(null);
        return;
      }
      if (msg?.type === 'mg-context-menu') {
        const rect = previewIframeRef.current?.getBoundingClientRect();
        const rawX = (rect?.left || 0) + (msg.clientX || 0);
        const rawY = (rect?.top || 0) + (msg.clientY || 0);
        const menuW = 224;
        const menuH = 190;
        setMailCtxMenu({
          x: Math.max(8, Math.min(rawX, window.innerWidth - menuW - 8)),
          y: Math.max(8, Math.min(rawY, window.innerHeight - menuH - 8)),
          nodeId: msg.nodeId || null,
          tag: msg.tag || 'element',
          outerHTML: msg.outerHTML || '',
          text: msg.text || '',
          href: msg.href || '',
          imgSrc: msg.imgSrc || '',
        });
      }
    };
    const dismiss = () => setMailCtxMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setMailCtxMenu(null);
    };
    window.addEventListener('message', onIframeMsg);
    window.addEventListener('mousedown', dismiss);
    window.addEventListener('blur', dismiss);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('message', onIframeMsg);
      window.removeEventListener('mousedown', dismiss);
      window.removeEventListener('blur', dismiss);
      window.removeEventListener('keydown', onKey);
    };
  }, []);

  useEffect(() => {
    const media = matchMedia('(prefers-color-scheme: dark)');
    const change = () => setSystemDark(media.matches);
    media.addEventListener('change', change);
    return () => media.removeEventListener('change', change);
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
    document.documentElement.dataset.style = uiStyle;
    document.documentElement.dataset.accent = accent;
    document.documentElement.style.colorScheme = dark ? 'dark' : 'light';
  }, [dark, uiStyle, accent]);

  useEffect(
    () => () => {
      if (copyTimer.current) clearTimeout(copyTimer.current);
    },
    [],
  );

  const listRequest = useRef(0);
  const currentView = useRef({ account: selected, folder, query });
  currentView.current = { account: selected, folder, query };
  const selectedAccount = selected === 'catchall' ? translate('Catch-all inbox') : selected;
  const serviceReady = status?.running === true;
  const activeConfigAddress = selected !== 'catchall' ? selected : accounts[0]?.address || '';

  const refreshFolders = useCallback(async () => {
    setFolderRevision((value) => value + 1);
  }, []);

  const saveExpansion = (address: string, expanded: boolean) => {
    if (expandedRef.current[address] === expanded) return;
    expandedRef.current = { ...expandedRef.current, [address]: expanded };
    setExpandedAccounts(expandedRef.current);
    void request('sidebar.update', { address, expanded }).catch(handleTreeError);
  };

  const refreshAccounts = useCallback(async () => {
    try {
      const items = await request<Account[]>('accounts.list');
      setAccounts(items);
      setComposeFrom((current) => (items.some((item) => item.address === current) ? current : items[0]?.address || ''));
    } catch (cause) {
      setError(errorMessage(cause));
    }
  }, []);

  const refreshMessages = useCallback(async () => {
    if (!serviceReady) return;
    const matchesView = () =>
      currentView.current.account === selected &&
      currentView.current.folder === folder &&
      currentView.current.query === query;
    if (!matchesView()) return;
    const sequence = ++listRequest.current;
    setBusy(true);
    try {
      const items = await request<MessageSummary[]>('messages.list', { account: selected, folder, query, limit: 500 });
      if (sequence !== listRequest.current || !matchesView()) return;
      setMessages(items);
      setCheckedUIDs((current) => new Set([...current].filter((uid) => items.some((item) => item.uid === uid))));
      setActiveUID((uid) => (items.some((item) => item.uid === uid) ? uid : null));
      setError('');
    } catch (cause) {
      if (sequence === listRequest.current && matchesView()) {
        setError(errorMessage(cause));
        setMessages([]);
      }
    } finally {
      if (sequence === listRequest.current) setBusy(false);
    }
  }, [selected, folder, query, serviceReady]);

  useEffect(() => {
    const unsubscribe = window.mailgrid.onEvent((event, data) => {
      if (event === 'update_status') setUpdates(data as UpdateSnapshot);
      if (event === 'startup_status')
        setStatus((current) => (current ? { ...current, startup: data as Status['startup'] } : current));
      if (event === 'unread_counts') setUnread(data as UnreadCounts);
      if (event === 'accounts_changed') void refreshAccounts();
      if (event === 'clipboard_copied') {
        const label = (data as { label?: string })?.label || 'Content';
        setCopied(translate('{label} copied to clipboard', { label: translate(label) }));
        if (copyTimer.current) clearTimeout(copyTimer.current);
        copyTimer.current = setTimeout(() => setCopied(''), 3000);
      }
      if (event === 'restart_required') {
        setStatus((current) => (current ? { ...current, updateReady: true } : current));
        setAppRestartPending(true);
        setRestartTarget('app');
      }
      if (event === 'ready') {
        void request<Status>('status')
          .then(setStatus)
          .catch((cause) => setError(errorMessage(cause)));
        void refreshAccounts();
        void request<UnreadCounts>('messages.unreadCounts').then(setUnread).catch(handleTreeError);
      }
      if (event === 'service_error') {
        setStatus(null);
        setError(String((data as { message?: string })?.message || 'Mail engine unavailable'));
      }
      if (event === 'notification_open') {
        const mail = data as { account: string };
        chooseMailbox(mail.account || 'catchall');
      }
      if ((event === 'message_received' || event === 'notification_test') && notificationsEnabled) {
        setIncoming(data as { account: string; from: string; subject: string });
        if (incomingTimer.current) clearTimeout(incomingTimer.current);
        incomingTimer.current = setTimeout(() => setIncoming(null), 10000);
      }
      if (event === 'notification_status')
        setStatus((current) => (current ? { ...current, notificationStatus: (data as { message: string }).message } : current));
      if (event === 'message_received' || event === 'mailbox_changed') {
        void refreshMessages();
        void refreshFolders();
      }
    });
    return unsubscribe;
  }, [refreshAccounts, refreshMessages, refreshFolders, notificationsEnabled]);

  useEffect(() => {
    void refreshFolders();
  }, [refreshFolders]);

  useEffect(() => {
    if (!notificationsEnabled) {
      setIncoming(null);
      if (incomingTimer.current) clearTimeout(incomingTimer.current);
    }
  }, [notificationsEnabled]);

  useEffect(() => {
    void request<UpdateSnapshot>('updates.get').then(setUpdates).catch(handleTreeError);
    void request<{ theme?: Settings['theme']; style?: UiStyle; accent?: AccentId }>('appearance.get')
      .then((val) => {
        if (val.style === 'modern' || val.style === 'glass') setUiStyle(val.style);
        if (val.accent && ACCENTS.some((a) => a.id === val.accent)) setAccent(val.accent);
      })
      .catch(() => {});
    void request<{ migrationNotice?: boolean }>('language.get')
      .then((value) => {
        if (value.migrationNotice)
          setNotice(
            translate(
              'Your previous language is not available as a complete offline translation. English is selected. Choose a language in Settings.',
            ),
          );
      })
      .catch(handleTreeError);
    void request<SidebarState>('sidebar.get')
      .then((value) => {
        expandedRef.current = value.expandedAccounts;
        setExpandedAccounts(value.expandedAccounts);
        setSidebarReady(true);
      })
      .catch((cause) => {
        handleTreeError(cause);
        setSidebarReady(true);
      });
    void request<Settings>('settings.get')
      .then((value) => {
        setSettings(value);
        setSavedTheme(value.theme);
        setNotificationsEnabled(value.notificationsEnabled);
      })
      .catch((cause) => setError(errorMessage(cause)));
    void request<Status>('status')
      .then((value) => {
        setStatus(value);
        if (value.running) {
          void refreshAccounts();
          void request<UnreadCounts>('messages.unreadCounts').then(setUnread).catch(handleTreeError);
        } else if (value.error) setError(value.error);
      })
      .catch((cause) => setError(errorMessage(cause)));
  }, []);

  useEffect(() => {
    const keydown = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey)) return;
      const target = event.target as HTMLElement;
      if (event.key.toLowerCase() === 'a' && !target.closest('input,textarea,[contenteditable="true"]')) {
        event.preventDefault();
        const content = target.closest('.preview-body,.env-config,.credential-box,.connection-credentials');
        if (content) {
          const range = document.createRange();
          range.selectNodeContents(content);
          const selection = getSelection();
          selection?.removeAllRanges();
          selection?.addRange(range);
        }
      }
      if (event.key.toLowerCase() === 'k') {
        event.preventDefault();
        listPanel.current?.querySelector<HTMLInputElement>('.search-wrap input')?.focus();
      }
      if (event.shiftKey && event.key.toLowerCase() === 'i') {
        event.preventDefault();
        setInspectOpen((v) => !v);
        setTab('html');
      }
    };
    document.addEventListener('keydown', keydown);
    return () => document.removeEventListener('keydown', keydown);
  }, []);

  useEffect(() => {
    const timer = setTimeout(() => void refreshMessages(), 180);
    return () => clearTimeout(timer);
  }, [refreshMessages]);

  useEffect(() => {
    if (activeUID === null || !serviceReady) {
      setDetail(null);
      return;
    }
    let cancelled = false;
    setDetail(null);
    request<MessageDetail>('messages.get', { account: selected, folder, uid: activeUID })
      .then(async (item) => {
        if (cancelled) return;
        setDetail(item);
        setTab(item.html ? 'html' : 'text');
        await request('messages.markRead', { account: selected, folder, uid: activeUID });
        if (!cancelled)
          setMessages((items) => items.map((m) => (m.uid === activeUID ? { ...m, unread: false } : m)));
      })
      .catch((cause) => {
        if (!cancelled) setError(errorMessage(cause));
      });
    return () => {
      cancelled = true;
    };
  }, [activeUID, selected, folder, serviceReady]);

  const current = useMemo(() => messages.find((item) => item.uid === activeUID), [messages, activeUID]);

  const toggleLightDark = (event: React.MouseEvent) => {
    const nextTheme: Settings['theme'] = dark ? 'light' : 'dark';
    runSmoothTransition(event, () => {
      setSavedTheme(nextTheme);
      setSettings((prev) => ({ ...prev, theme: nextTheme }));
    });
    void request('appearance.set', { theme: nextTheme }).catch(() => {});
  };

  const changeUiStyle = (next: UiStyle, event: React.MouseEvent) => {
    if (next === uiStyle) return;
    runSmoothTransition(event, () => setUiStyle(next));
    void request('appearance.set', { style: next }).catch(() => {});
  };

  const changeAccent = (next: AccentId) => {
    setAccent(next);
    void request('appearance.set', { accent: next }).catch(() => {});
  };

  const chooseMailbox = (account: string, nextFolder = 'INBOX') => {
    if (account !== 'catchall' && sidebarReady) saveExpansion(account, true);
    listRequest.current++;
    setCheckedUIDs(new Set());
    setAllMatching(false);
    setSelected(account);
    setFolder(nextFolder);
    setActiveUID(null);
    setDetail(null);
    setQuery('');
  };

  const toggleAccount = (address: string) => {
    const next = !expandedRef.current[address];
    saveExpansion(address, next);
    if (next) chooseMailbox(address);
  };

  const openConnection = async (address?: string) => {
    try {
      setSettings(await request<Settings>('settings.get'));
      setConnectionAddress(address || activeConfigAddress);
      setError('');
      setModal('connection');
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const quickCopyFramework = async () => {
    if (!activeConfigAddress) {
      await openConnection();
      return;
    }
    try {
      const cred = await request<{ password: string | null }>('accounts.credentials', { address: activeConfigAddress });
      if (!cred.password) {
        await openConnection(activeConfigAddress);
        return;
      }
      const fwMeta = FRAMEWORKS.find((f) => f.id === framework) || FRAMEWORKS[0];
      const text = frameworkConfig(framework, activeConfigAddress, cred.password, status?.ports || settings.ports);
      await window.mailgrid.copy(text, `${fwMeta.label}`);
      setQuickCopied('fw');
      setTimeout(() => setQuickCopied((cur) => (cur === 'fw' ? '' : cur)), 1600);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const quickCopyPassword = async () => {
    if (!activeConfigAddress) {
      await openConnection();
      return;
    }
    try {
      const cred = await request<{ password: string | null }>('accounts.credentials', { address: activeConfigAddress });
      if (!cred.password) {
        await openConnection(activeConfigAddress);
        return;
      }
      await window.mailgrid.copy(cred.password, 'Account password');
      setQuickCopied('pass');
      setTimeout(() => setQuickCopied((cur) => (cur === 'pass' ? '' : cur)), 1600);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const openPasswordChange = (address: string) => {
    setEditingAccount(address);
    setError('');
    setModal('changePassword');
  };

  const openSettings = async () => {
    try {
      setSettings(await request<Settings>('settings.get'));
      setModal('settings');
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const createAccount = async () => {
    setBusy(true);
    try {
      const value = await request<{ address: string; password: string }>('accounts.create', {
        address: newAddress,
        password: newPassword,
      });
      setRevealed(value);
      setModal('password');
      setNewAddress('');
      setNewPassword('');
      await refreshAccounts();
      chooseMailbox(value.address);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  const sendMessage = async () => {
    setBusy(true);
    try {
      await request('compose.send', {
        from: composeFrom,
        to: composeTo.split(/[;,\s]+/).filter(Boolean),
        subject: composeSubject,
        text: composeText,
      });
      setModal(null);
      setComposeTo('');
      setComposeSubject('');
      setComposeText('');
      setNotice(translate('Test email delivered locally'));
      setTimeout(() => setNotice(''), 3500);
      if (selected === composeFrom && folder === 'Sent') void refreshMessages();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  const applyMessageAction = async (
    action: 'trash' | 'restore' | 'delete' | 'read' | 'unread',
    singleUID?: number,
  ) => {
    const sameView = () =>
      currentView.current.account === selected &&
      currentView.current.folder === folder &&
      currentView.current.query === query;
    const all = singleUID === undefined && allMatching;
    const uids = singleUID === undefined ? [...checkedUIDs] : [singleUID];
    if (!all && !uids.length) return;
    if (
      action === 'delete' &&
      !window.confirm(translate('Permanently delete the selected email(s)? This cannot be undone.'))
    )
      return;
    setActionBusy(true);
    try {
      const result = await request<{ count: number }>('messages.update', {
        account: selected,
        folder,
        uids,
        all,
        query,
        action,
      });
      if (sameView()) {
        if (action !== 'read' && (all || (activeUID !== null && uids.includes(activeUID)))) {
          setActiveUID(null);
          setDetail(null);
        }
        setCheckedUIDs(new Set());
        setAllMatching(false);
      }
      const actions = {
        trash: { one: '{count} email moved to Trash', other: '{count} emails moved to Trash' },
        restore: { one: '{count} email restored to Inbox', other: '{count} emails restored to Inbox' },
        delete: { one: '{count} email permanently deleted', other: '{count} emails permanently deleted' },
        read: { one: '{count} email marked as read', other: '{count} emails marked as read' },
        unread: { one: '{count} email marked as unread', other: '{count} emails marked as unread' },
      };
      setNotice(plural(result.count, actions[action]));
      setTimeout(() => setNotice(''), 4000);
      await refreshMessages();
      await refreshFolders();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setActionBusy(false);
    }
  };

  const toggleAll = (checked: boolean) => {
    const selecting = checked && messages.length > 0;
    setAllMatching(selecting);
    setCheckedUIDs(new Set(selecting ? messages.map((message) => message.uid) : []));
  };

  const toggleMessage = (uid: number, checked: boolean) => {
    setCheckedUIDs((current) => {
      const next = new Set(allMatching ? messages.map((message) => message.uid) : current);
      if (checked) next.add(uid);
      else next.delete(uid);
      return next;
    });
    setAllMatching(false);
  };

  const selectionCount = allMatching ? messages.length : checkedUIDs.size;

  const downloadAttachment = async (item: Attachment) => {
    if (activeUID === null) return;
    try {
      const result = await request<Attachment>('messages.attachment', {
        account: selected,
        folder,
        uid: activeUID,
        index: item.index,
      });
      const bytes = Uint8Array.from(atob(result.data || ''), (char) => char.charCodeAt(0));
      const url = URL.createObjectURL(new Blob([bytes], { type: result.type || 'application/octet-stream' }));
      const link = document.createElement('a');
      link.href = url;
      link.download = result.name;
      link.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const saveSettings = async () => {
    setBusy(true);
    try {
      const result = await request<{ restartRequired: boolean; startup: Status['startup'] }>('settings.update', settings);
      setNotificationsEnabled(settings.notificationsEnabled);
      setSavedTheme(settings.theme);
      setStatus(await request<Status>('status'));
      setError(result.startup?.error || '');
      setModal(result.startup?.error ? 'settings' : null);
      if (result.restartRequired) {
        setModal(null);
        setRestartTarget('service');
      }
      setNotice(translate('Settings saved'));
      setTimeout(() => setNotice(''), 3000);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  const changeAccountPassword = async (password: string) => {
    setBusy(true);
    try {
      const value = await request<{ address: string; password: string }>('accounts.updatePassword', {
        address: editingAccount,
        password,
      });
      setRevealed(value);
      setModal('password');
      setError('');
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  const removeAccount = async (address: string) => {
    if (!window.confirm(translate('Delete {address} and all of its test mail?', { address }))) return;
    try {
      await request('accounts.delete', { address });
      if (selected === address) chooseMailbox('catchall');
      await refreshAccounts();
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const restartService = async () => {
    try {
      await window.mailgrid.restart();
      setStatus(await request<Status>('status'));
      await refreshAccounts();
      setError('');
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const openPermission = (kind: 'notifications' | 'startup' | 'privacy') => {
    void window.mailgrid.openSystemSettings(kind).catch((cause) => setError(errorMessage(cause)));
  };

  return (
    <div className={`app-frame style-${uiStyle}`}>
      {/* Top Studio Header Bar with Animated Sun/Moon + Theme & Accent Popover */}
      <header className="studio-header">
        <div className="studio-header-left">
          <button
            className="icon-only header-pill-btn"
            title="Toggle sidebar"
            aria-label="Toggle sidebar"
            onClick={() => setSidebarCollapsed((v) => !v)}
          >
            <PanelLeft size={16} />
          </button>
          <span className="studio-title">Mail Grid</span>
          <span className="studio-ports-pill">
            127.0.0.1 · SMTP :{status?.ports?.smtp || settings.ports.smtp} · IMAP :{status?.ports?.imap || settings.ports.imap} · POP3 :{status?.ports?.pop3 || settings.ports.pop3}
          </span>
        </div>

        <div className="studio-header-right">
          <button className="header-pill-btn accent-pill" onClick={() => setShowMcp(true)}>
            <Bot size={14} />
            <span>MCP Agents</span>
          </button>

          {updates?.release && (
            <button className="header-pill-btn" onClick={() => setShowUpdates(true)}>
              <span className="update-dot" />
              <span>
                {updates.phase === 'ready'
                  ? translate('Update ready to install')
                  : translate('Update available · {version}', { version: updates.release.version })}
              </span>
            </button>
          )}

          {/* Animated Sun / Moon Light-Dark Toggle */}
          <button
            className="header-mode-toggle"
            title={dark ? 'Switch to light mode' : 'Switch to dark mode'}
            aria-label="Toggle light or dark mode"
            onClick={toggleLightDark}
          >
            <Sun size={15} className="icon-sun" />
            <Moon size={14} className="icon-moon" />
          </button>

          {/* Theme (Modern / Liquid Glass) & 6-Swatch Accent Popover */}
          <div className="appearance-menu-wrap">
            <button
              className="header-pill-btn"
              onClick={() => setAppearancePopover((v) => !v)}
              aria-expanded={appearancePopover}
            >
              <span className="accent-swatch-dot" />
              <Palette size={14} />
              <span>{uiStyle === 'glass' ? 'Liquid Glass' : 'Modern'}</span>
            </button>
            {appearancePopover && (
              <div className="appearance-popover" role="dialog" aria-label="Theme and Accent">
                <div className="appearance-pop-title">Theme</div>
                <div className="appearance-style-grid">
                  <button
                    className={uiStyle === 'modern' ? 'active' : ''}
                    onClick={(e) => changeUiStyle('modern', e)}
                  >
                    Modern
                  </button>
                  <button
                    className={uiStyle === 'glass' ? 'active' : ''}
                    onClick={(e) => changeUiStyle('glass', e)}
                  >
                    Liquid Glass
                  </button>
                </div>
                <div className="appearance-pop-title" style={{ marginTop: 10 }}>
                  Accent color
                </div>
                <div className="appearance-swatches">
                  {ACCENTS.map((a) => (
                    <button
                      key={a.id}
                      title={a.label}
                      className={`swatch-btn ${accent === a.id ? 'selected' : ''}`}
                      style={{ background: a.hex, color: a.hex }}
                      onClick={() => changeAccent(a.id)}
                    >
                      {accent === a.id && <Check size={11} color="#fff" strokeWidth={3} />}
                    </button>
                  ))}
                </div>
              </div>
            )}
          </div>
        </div>
      </header>

      <div className={`app-shell ${sidebarCollapsed ? 'sidebar-collapsed' : ''}`}>
        <aside className="sidebar">
          <div className="brand">
            <div className="brand-mark">
              <Mail size={20} strokeWidth={2.3} />
            </div>
            <div>
              <strong>{translate('Mail Grid')}</strong>
              <small>{translate('LOCAL EMAIL STUDIO')}</small>
            </div>
            {unread.total > 0 && <UnreadCount count={unread.total} />}
          </div>

          <button
            className="compose-button"
            onClick={() => setModal('compose')}
            disabled={!accounts.length || !serviceReady}
          >
            <Plus size={18} />
            {translate(' Compose email')}
          </button>

          <div className="side-scroll">
            <div className="side-label">{translate('WORKSPACE')}</div>
            <button
              className={`nav-item ${selected === 'catchall' && folder === 'INBOX' ? 'selected' : ''}`}
              onClick={() => chooseMailbox('catchall')}
              aria-label={translate('Catch-all inbox')}
            >
              <Inbox size={18} />
              <span className="account-name">{translate('Catch-all inbox')}</span>
              <UnreadCount count={unread.accounts.catchall?.total} />
            </button>
            {selected === 'catchall' && (
              <div className="account-folders">
                <button
                  className={folder === 'Trash' ? 'active' : ''}
                  onClick={() => chooseMailbox('catchall', 'Trash')}
                >
                  <Trash2 size={15} />
                  {translate(' Trash')}
                </button>
              </div>
            )}

            <div className="side-label accounts-label">
              <span>{translate('ACCOUNTS')}</span>
              <button className="icon-only small" title={translate('Add account')} onClick={() => setModal('account')}>
                <Plus size={16} />
              </button>
            </div>

            {accounts.length === 0 && (
              <p className="sidebar-hint">{translate('Create your first local email account.')}</p>
            )}
            {accounts.map((e) => (
              <AccountTree
                address={e.address}
                expanded={expandedAccounts[e.address] === true}
                ready={sidebarReady && serviceReady}
                selected={selected}
                folder={folder}
                revision={folderRevision}
                counts={unread.accounts[e.address]}
                onToggle={() => toggleAccount(e.address)}
                onFolder={(t) => chooseMailbox(e.address, t)}
                onError={handleTreeError}
                key={e.address}
              />
            ))}
          </div>

          <div className="sidebar-bottom">
            <button
              className={`sidebar-action ${updates?.release ? 'update-notice' : ''}`}
              onClick={() => setShowUpdates(true)}
            >
              <ArrowDownToLine size={17} />
              {updates?.phase === 'ready'
                ? translate('Update ready to install')
                : updates?.phase === 'paused'
                  ? translate('Download paused')
                  : updates?.phase === 'retrying'
                    ? translate('Waiting to resume download')
                    : updates?.phase === 'verifying'
                      ? translate('Verifying download…')
                      : updates?.phase === 'downloading'
                        ? translate('Downloading update {percent}%', {
                            percent: number(Math.floor(updates.progress || 0)),
                          })
                        : updates?.release
                          ? translate('Update available · {version}', { version: updates.release.version })
                          : translate('Software updates')}
              {updates?.release && <span className="update-dot" />}
            </button>
            <button className="sidebar-action" onClick={() => setShowMcp(true)}>
              <Bot size={17} />
              AI Agents (MCP)
            </button>
            <button className="sidebar-action" onClick={() => void openConnection()}>
              <CircleHelp size={17} />
              {translate(' Connection settings')}
            </button>
            <button className="sidebar-action" onClick={() => setModal('accounts')}>
              <Settings2 size={17} />
              {translate(' Accounts & passwords')}
            </button>
            <button className="sidebar-action" onClick={() => void openSettings()}>
              <Settings2 size={17} />
              {translate(' Settings')}
            </button>
            {(status?.startup?.error || status?.notificationStatus) && (
              <button className="sidebar-action permission-notice" onClick={() => void openSettings()}>
                <ShieldCheck size={16} />
                {translate('Review system permissions')}
              </button>
            )}
            {(status?.restartPending || appRestartPending) && (
              <button
                className="sidebar-action restart-notice"
                onClick={() => setRestartTarget(appRestartPending ? 'app' : 'service')}
              >
                <RefreshCw size={16} />
                {appRestartPending ? translate('App restart available') : translate('Restart mail service')}
              </button>
            )}
            <div className="service-indicator">
              <span className="service-indicator-left">
                <span className={serviceReady ? 'status-dot' : 'status-dot offline'} />
                <span className="truncate">
                  {serviceReady ? translate('Mail service running') : translate('Mail service offline')}
                </span>
              </span>
              <span className="service-port-tag">:{status?.ports.smtp ?? 1025}</span>
            </div>
          </div>
        </aside>

        <section
          className="mail-list-panel"
          ref={listPanel}
          tabIndex={-1}
          onKeyDown={(e) => {
            if ((e.target as HTMLElement).closest('input:not([type="checkbox"]),textarea,[contenteditable="true"]'))
              return;
            if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'a') {
              e.preventDefault();
              toggleAll(true);
            }
            if (e.key === 'Escape') toggleAll(false);
          }}
        >
          <div className="panel-heading">
            <div className="eyebrow">{translate('MAILBOX')}</div>
            <div className="heading-line">
              <h1>
                {folder === 'Trash'
                  ? translate('Trash')
                  : selected === 'catchall'
                    ? translate('Catch-all inbox')
                    : folder === 'Sent'
                      ? translate('Sent mail')
                      : folder === 'INBOX'
                        ? translate('Inbox')
                        : folder}
              </h1>
              <button className="icon-only" title={translate('Refresh')} onClick={() => void refreshMessages()}>
                <RefreshCw size={17} className={busy ? 'spin' : ''} />
              </button>
            </div>
            <p>
              {selected === 'catchall'
                ? translate('Every address without a local account lands here.')
                : selectedAccount}
            </p>

            {/* Quick Multi-Framework Selected-Account Config Copy Strip */}
            <div className="quick-config-strip">
              <div className="quick-config-top">
                <ThemedSelect
                  compact
                  ariaLabel="Framework configuration format"
                  value={framework}
                  onChange={(val) => setFramework(val as FrameworkId)}
                  options={FRAMEWORKS.map((fw) => ({
                    value: fw.id,
                    label: fw.label,
                    badge:
                      fw.id === 'laravel'
                        ? 'PHP'
                        : fw.id === 'nodemailer'
                          ? 'JS'
                          : fw.id === 'django'
                            ? 'PY'
                            : fw.id === 'rails'
                              ? 'RB'
                              : fw.id === 'symfony'
                                ? 'DSN'
                                : fw.id === 'go'
                                  ? 'GO'
                                  : fw.id === 'rust'
                                    ? 'RS'
                                    : fw.id === 'spring'
                                      ? 'JVM'
                                      : 'URI',
                  }))}
                />
                <button
                  className={`quick-copy-btn ${quickCopied === 'fw' ? 'copied-flash' : ''}`}
                  onClick={() => void quickCopyFramework()}
                >
                  {quickCopied === 'fw' ? <Check size={12} /> : <Copy size={12} />}
                  {quickCopied === 'fw' ? 'Copied' : 'Copy'}
                </button>
                {activeConfigAddress && (
                  <button
                    className={`quick-pass-btn ${quickCopied === 'pass' ? 'copied-flash' : ''}`}
                    onClick={() => void quickCopyPassword()}
                    title="Copy account password"
                  >
                    {quickCopied === 'pass' ? <Check size={12} /> : 'Pass'}
                  </button>
                )}
              </div>
              <div className="mailbox-actions">
                <button onClick={() => void openConnection()}>
                  <Copy size={13} />
                  {translate(' Connection settings')}
                </button>
                {selected !== 'catchall' && (
                  <button onClick={() => setModal('accounts')}>
                    <Settings2 size={13} />
                    {translate(' Manage account')}
                  </button>
                )}
              </div>
            </div>
          </div>

          <div className="search-wrap">
            <Search size={17} />
            <input
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                toggleAll(false);
              }}
              placeholder={translate('Search messages')}
              aria-label={translate('Search messages')}
            />
            <span className="shortcut">{translate('⌘ K')}</span>
          </div>

          <div className="list-meta">
            <label className="select-all">
              <input
                type="checkbox"
                aria-label={translate('Select all matching messages')}
                checked={allMatching && messages.length > 0}
                ref={(e) => {
                  if (e) e.indeterminate = !allMatching && checkedUIDs.size > 0;
                }}
                disabled={!messages.length || actionBusy}
                onChange={(e) => toggleAll(e.target.checked)}
              />
              <span>
                {selectionCount
                  ? allMatching
                    ? translate('All matching selected')
                    : translate('{count} selected', { count: number(selectionCount) })
                  : messages.length === 500
                    ? translate('{count}+ messages', { count: number(messages.length) })
                    : plural(messages.length, { one: '{count} message', other: '{count} messages' })}
              </span>
            </label>
            <span>
              {translate('Newest first ')}
              <ChevronDown size={13} />
            </span>
          </div>

          {/* Bulk Actions: Always offers Permanent Deletion alongside Move to Trash! */}
          {selectionCount > 0 && (
            <div className="bulk-actions">
              <button
                title={translate('Mark selected as read')}
                onClick={() => void applyMessageAction('read')}
                disabled={actionBusy}
              >
                <MailOpen size={14} />
                {translate(' Read')}
              </button>
              <button
                title={translate('Mark selected as unread')}
                onClick={() => void applyMessageAction('unread')}
                disabled={actionBusy}
              >
                <Mail size={14} />
                {translate(' Unread')}
              </button>
              {folder === 'Trash' && (
                <button onClick={() => void applyMessageAction('restore')} disabled={actionBusy}>
                  <Undo2 size={14} />
                  {translate(' Restore to Inbox')}
                </button>
              )}
              {folder !== 'Trash' && (
                <button onClick={() => void applyMessageAction('trash')} disabled={actionBusy}>
                  <Trash2 size={14} />
                  {translate('Move to Trash')}
                </button>
              )}
              <button
                className="danger-bulk-btn"
                onClick={() => void applyMessageAction('delete')}
                disabled={actionBusy}
              >
                <Trash2 size={14} />
                {translate('Delete forever')}
              </button>
              <button onClick={() => toggleAll(false)} disabled={actionBusy}>
                {translate('Clear selection')}
              </button>
            </div>
          )}

          <div className="message-list">
            {messages.length === 0 && (
              <div className="empty-list">
                <div className="empty-icon">
                  <MailPlus size={27} />
                </div>
                <h3>{query ? translate('No matching mail') : translate('Your inbox is ready')}</h3>
                <p>
                  {query
                    ? translate('Try another sender, recipient, or subject.')
                    : translate('Send an email to 127.0.0.1 using the SMTP settings and it will appear here.')}
                </p>
                <button className="text-button" onClick={() => void openConnection()}>
                  {translate('View connection settings →')}
                </button>
              </div>
            )}
            {messages.map((e) => (
              <div
                className={`message-row ${activeUID === e.uid ? 'active' : ''} ${e.unread ? 'unread' : ''} ${allMatching || checkedUIDs.has(e.uid) ? 'checked' : ''}`}
                key={e.uid}
              >
                <input
                  className="message-checkbox"
                  type="checkbox"
                  aria-label={translate('Select {subject}', { subject: e.subject || translate('(no subject)') })}
                  checked={allMatching || checkedUIDs.has(e.uid)}
                  onChange={(t) => toggleMessage(e.uid, t.target.checked)}
                  disabled={actionBusy}
                />
                <button
                  className="message-open"
                  onClick={(t) => {
                    if (t.metaKey || t.ctrlKey) toggleMessage(e.uid, !(allMatching || checkedUIDs.has(e.uid)));
                    else setActiveUID(e.uid);
                  }}
                >
                  <span className="message-dot">{e.unread ? translate('•') : ''}</span>
                  <span className="message-content">
                    <span className="message-top">
                      <strong>{e.from || translate('(unknown sender)')}</strong>
                      <time>{dateLabel(e.date)}</time>
                    </span>
                    <span className="message-subject">{e.subject || translate('(no subject)')}</span>
                    <span className="message-preview">
                      {translate('To ')}
                      {e.to || translate('a local recipient')} · {formatSize(e.size)}
                    </span>
                  </span>
                </button>
              </div>
            ))}
          </div>
        </section>

        <main className="reader-panel">
          <div className="reader-toolbar">
            <div className="reader-toolbar-left">
              <span className="toolbar-label">{translate('MESSAGE PREVIEW')}</span>
              {detail && tab === 'html' && (
                <div className="viewport-toggle">
                  <button
                    className={previewViewport === 'desktop' ? 'active' : ''}
                    onClick={() => setPreviewViewport('desktop')}
                  >
                    Desktop
                  </button>
                  <button
                    className={previewViewport === 'mobile' ? 'active' : ''}
                    onClick={() => setPreviewViewport('mobile')}
                  >
                    375px
                  </button>
                </div>
              )}
            </div>
            <div>
              <button
                className={`secondary delete-mail-button ${inspectOpen ? 'inspect-active-btn' : ''}`}
                onClick={() => {
                  setInspectOpen((v) => !v);
                  setTab('html');
                }}
                disabled={!detail}
                title="Inspect email HTML & CSS (Cmd/Ctrl+Shift+I)"
              >
                <Code2 size={15} />
                Inspect
              </button>
              <button
                className="secondary delete-mail-button"
                onClick={() => activeUID !== null && void applyMessageAction(current?.unread ? 'read' : 'unread', activeUID)}
                disabled={!detail || actionBusy}
              >
                <Mail size={15} />
                {current?.unread ? translate('Mark as read') : translate('Mark as unread')}
              </button>
              {folder === 'Trash' && (
                <button
                  className="secondary delete-mail-button"
                  onClick={() => activeUID !== null && void applyMessageAction('restore', activeUID)}
                  disabled={!detail || actionBusy}
                >
                  <Undo2 size={15} />
                  {translate(' Restore')}
                </button>
              )}
              <button
                className="secondary delete-mail-button"
                title={translate('Delete message')}
                onClick={() =>
                  activeUID !== null && void applyMessageAction(folder === 'Trash' ? 'delete' : 'trash', activeUID)
                }
                disabled={!detail || actionBusy}
              >
                <Trash2 size={15} />
                {folder === 'Trash' ? translate('Delete forever') : translate('Move to Trash')}
              </button>
            </div>
          </div>

          {detail ? (
            <div className="reader-split-wrap">
              <div className="reader-content">
                <button className="back-button" onClick={() => setActiveUID(null)}>
                  <ArrowLeft size={16} />
                  {translate(' Back to messages')}
                </button>
                <div className="message-header">
                  <div className="message-category">
                    <span className="category-dot" />
                    {translate(' LOCAL MESSAGE')}
                    {previewMeta && previewMeta.localAssets.length > 0 && (
                      <span className="asset-pill ok">
                        ✓ {previewMeta.localAssets.length} local asset(s) loaded
                      </span>
                    )}
                    {previewMeta && previewMeta.blockedAssets.length > 0 && (
                      <span className="asset-pill blocked">
                        {previewMeta.blockedAssets.length} remote blocked
                      </span>
                    )}
                  </div>
                  <h2>{detail.subject || translate('(no subject)')}</h2>
                  <div className="sender-line">
                    <div className="sender-avatar">
                      {(detail.from.match(/[a-z0-9]/i)?.[0] || '?').toUpperCase()}
                    </div>
                    <div className="sender-details">
                      <strong>{detail.from || translate('(unknown sender)')}</strong>
                      <span>
                        {translate('To: ')}
                        {detail.deliveredTo || detail.to || translate('(unknown recipient)')}
                      </span>
                    </div>
                    <span className="full-date">
                      {current?.date ? new Date(current.date * 1e3).toLocaleString(currentLanguage()) : detail.date}
                    </span>
                  </div>
                </div>

                {detail.attachments.length > 0 && (
                  <div className="attachment-section">
                    <div className="attachment-title">
                      {translate('ATTACHMENTS ')}
                      <span>{number(detail.attachments.length)}</span>
                    </div>
                    <div className="attachments">
                      {detail.attachments.map((e) => (
                        <button onClick={() => void downloadAttachment(e)} key={e.index}>
                          <FileText size={18} />
                          <span>
                            <strong>{e.name}</strong>
                            <small>{formatSize(e.size)}</small>
                          </span>
                          <ArrowDownToLine size={16} />
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                <div className="preview-section">
                  <div className="preview-tabs">
                    {(['html', 'text', 'headers', 'raw'] as const).map((e) => (
                      <button className={tab === e ? 'active' : ''} onClick={() => setTab(e)} key={e}>
                        {e === 'html'
                          ? translate('HTML preview')
                          : e === 'text'
                            ? translate('Plain text')
                            : e === 'headers'
                              ? translate('Headers')
                              : translate('Raw source')}
                      </button>
                    ))}
                  </div>
                  <div
                    className="preview-body"
                    style={
                      tab === 'html' && previewViewport === 'mobile'
                        ? { maxWidth: 375, marginInline: 'auto' }
                        : undefined
                    }
                    tabIndex={0}
                    onContextMenu={(e) => {
                      if (tab === 'html') return;
                      e.preventDefault();
                      const rawContent =
                        tab === 'text' ? detail.text : tab === 'headers' ? detail.headers : detail.raw;
                      setMailCtxMenu({
                        x: Math.max(8, Math.min(e.clientX, window.innerWidth - 232)),
                        y: Math.max(8, Math.min(e.clientY, window.innerHeight - 150)),
                        nodeId: null,
                        tag: tab,
                        outerHTML: '',
                        text: rawContent || '',
                        href: '',
                        imgSrc: '',
                      });
                    }}
                  >
                    {tab === 'html' ? (
                      previewMeta ? (
                        <iframe
                          ref={previewIframeRef}
                          title={translate('Safe email preview')}
                          sandbox="allow-popups allow-scripts"
                          srcDoc={previewMeta.html}
                        />
                      ) : (
                        <div className="no-content">{translate('This email has no readable content.')}</div>
                      )
                    ) : tab === 'text' ? (
                      <LinkedText
                        text={detail.text || translate('This email has no plain text version.')}
                        onError={(e) => setError(errorMessage(e))}
                      />
                    ) : (
                      <pre>{tab === 'headers' ? detail.headers : detail.raw}</pre>
                    )}
                  </div>
                </div>
              </div>

              {inspectOpen && tab === 'html' && (
                <MailInspector
                  iframeRef={previewIframeRef}
                  initialNodeId={inspectTargetId}
                  localAssets={previewMeta?.localAssets || []}
                  blockedAssets={previewMeta?.blockedAssets || []}
                  onClose={() => {
                    setInspectOpen(false);
                    setInspectTargetId(null);
                  }}
                />
              )}
            </div>
          ) : (
            <div className="reader-empty">
              <div className="reader-empty-illustration">
                <div className="envelope-back" />
                <Mail size={53} strokeWidth={1.25} />
              </div>
              <h2>{translate('See every detail of your test emails')}</h2>
              <p>{translate('Select a message to inspect its content, headers, raw source, and attachments.')}</p>
              <div className="safe-note">
                <ShieldCheck size={17} />
                {translate(' Everything stays on this computer')}
              </div>
            </div>
          )}
        </main>
      </div>

      {/* Right-Click Mail Context Menu (Browser DevTools Inspect) */}
      {mailCtxMenu && (
        <div
          className="mg-context-menu"
          role="menu"
          style={{ left: mailCtxMenu.x, top: mailCtxMenu.y }}
          onMouseDown={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            role="menuitem"
            className="mg-ctx-item primary-ctx"
            onClick={() => {
              const target = mailCtxMenu.nodeId;
              setMailCtxMenu(null);
              if (tab !== 'html') setTab('html');
              setInspectTargetId(target);
              setInspectOpen(true);
              if (target) {
                setTimeout(() => {
                  previewIframeRef.current?.contentWindow?.postMessage(
                    { type: 'mg-inspector-select', id: target, scroll: true },
                    '*',
                  );
                }, 40);
              }
            }}
          >
            <Code2 size={14} />
            <span>Inspect &lt;{mailCtxMenu.tag}&gt;</span>
            <kbd>⌥⌘I</kbd>
          </button>

          {mailCtxMenu.outerHTML && (
            <button
              type="button"
              role="menuitem"
              className="mg-ctx-item"
              onClick={() => {
                const html = mailCtxMenu.outerHTML;
                setMailCtxMenu(null);
                void window.mailgrid.copy(html, 'Element HTML');
              }}
            >
              <Copy size={14} />
              <span>Copy element HTML</span>
            </button>
          )}

          {mailCtxMenu.text && (
            <button
              type="button"
              role="menuitem"
              className="mg-ctx-item"
              onClick={() => {
                const txt = mailCtxMenu.text;
                setMailCtxMenu(null);
                void window.mailgrid.copy(txt, 'Text');
              }}
            >
              <Copy size={14} />
              <span>Copy text</span>
            </button>
          )}

          {mailCtxMenu.href && (
            <button
              type="button"
              role="menuitem"
              className="mg-ctx-item"
              onClick={() => {
                const url = mailCtxMenu.href;
                setMailCtxMenu(null);
                void window.mailgrid.copy(url, 'Link address');
              }}
            >
              <Copy size={14} />
              <span>Copy link address</span>
            </button>
          )}

          {mailCtxMenu.imgSrc && (
            <button
              type="button"
              role="menuitem"
              className="mg-ctx-item"
              onClick={() => {
                const src = mailCtxMenu.imgSrc;
                setMailCtxMenu(null);
                void window.mailgrid.copy(src, 'Image URL');
              }}
            >
              <Copy size={14} />
              <span>Copy image URL</span>
            </button>
          )}
        </div>
      )}

      {/* Unified Bottom-Left Pop Notification Stack (respects Theme, Mode & Accent) */}
      {(incoming || copied || notice || error) && (
        <div className="mg-pop-stack" aria-live="polite">
          {incoming && (
            <div className="mg-pop-card tone-accent" role="status">
              <span className="mg-pop-icon">
                <Mail size={15} />
              </span>
              <div className="mg-pop-body">
                <span className="mg-pop-eyebrow">{translate(' New email').trim()}</span>
                <strong className="mg-pop-title">{incoming.subject || translate('(no subject)')}</strong>
                <span className="mg-pop-desc">{incoming.from || translate('Unknown sender')}</span>
                <div className="mg-pop-actions">
                  <button
                    type="button"
                    className="mg-pop-action-pill"
                    onClick={() => {
                      chooseMailbox(incoming.account || 'catchall');
                      setIncoming(null);
                    }}
                  >
                    {translate('Open inbox →')}
                  </button>
                  {status?.notificationStatus && (
                    <button
                      type="button"
                      className="mg-pop-action-pill subtle"
                      onClick={() => openPermission('notifications')}
                    >
                      {translate('Enable system notifications →')}
                    </button>
                  )}
                </div>
              </div>
              <button
                type="button"
                className="mg-pop-close"
                aria-label={translate('Dismiss new email notification')}
                onClick={() => setIncoming(null)}
              >
                <X size={14} />
              </button>
              <span className="mg-pop-bar" />
            </div>
          )}

          {(copied || notice) && (
            <div className="mg-pop-card tone-accent" role="status" key={copied || notice}>
              <span className="mg-pop-icon">
                <Check size={15} />
              </span>
              <div className="mg-pop-body">
                <strong className="mg-pop-title">{copied || notice}</strong>
              </div>
              <button
                type="button"
                className="mg-pop-close"
                aria-label={translate('Close')}
                onClick={() => {
                  setCopied('');
                  setNotice('');
                }}
              >
                <X size={14} />
              </button>
              <span className="mg-pop-bar short" />
            </div>
          )}

          {error && (
            <div className="mg-pop-card tone-danger" role="alert">
              <span className="mg-pop-icon">
                <AlertCircle size={15} />
              </span>
              <div className="mg-pop-body">
                <strong className="mg-pop-title">{error}</strong>
                {!serviceReady && (
                  <div className="mg-pop-actions">
                    <button type="button" className="mg-pop-action-pill" onClick={() => void restartService()}>
                      {translate('Retry')}
                    </button>
                  </div>
                )}
              </div>
              <button
                type="button"
                className="mg-pop-close"
                aria-label={translate('Dismiss error')}
                onClick={() => setError('')}
              >
                <X size={14} />
              </button>
            </div>
          )}
        </div>
      )}

      {modal && (
        <div
          className="modal-backdrop"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setModal(null);
          }}
        >
          <div
            className={`modal ${modal === 'compose' ? 'compose-modal' : modal === 'connection' || modal === 'accounts' ? 'wide-modal' : ''}`}
            role="dialog"
            aria-modal="true"
          >
            <div className="modal-heading">
              <div>
                <span className="eyebrow">{translate('MAIL GRID')}</span>
                <h2>
                  {modal === 'account'
                    ? translate('Create local account')
                    : modal === 'compose'
                      ? translate('Compose test email')
                      : modal === 'settings'
                        ? translate('Settings')
                        : modal === 'connection'
                          ? translate('Connection settings')
                          : modal === 'accounts'
                            ? translate('Accounts & passwords')
                            : modal === 'changePassword'
                              ? translate('Change account password')
                              : translate('Account password')}
                </h2>
              </div>
              <button className="icon-only" aria-label={translate('Close dialog')} onClick={() => setModal(null)}>
                <X size={20} />
              </button>
            </div>

            {modal === 'account' && (
              <>
                <p className="modal-intro">
                  {translate('Create an address you can open in Thunderbird or use in your application tests.')}
                </p>
                <label>
                  {translate('Email address')}
                  <input
                    value={newAddress}
                    onChange={(e) => setNewAddress(e.target.value)}
                    placeholder={translate('alice@mailgrid.test')}
                    autoFocus
                  />
                </label>
                <label>
                  {translate('Password ')}
                  <span className="optional">{translate('optional')}</span>
                  <input
                    type="password"
                    value={newPassword}
                    onChange={(e) => setNewPassword(e.target.value)}
                    placeholder={translate('Leave blank to generate a secure password')}
                  />
                </label>
                <p className="field-help">
                  {translate(
                    'No length or complexity rules. Leave blank to generate a password. Connection settings are available after creating the account.',
                  )}
                </p>
                <div className="modal-actions">
                  <button className="secondary" onClick={() => setModal(null)}>
                    {translate('Cancel')}
                  </button>
                  <button className="primary" onClick={() => void createAccount()} disabled={busy || !newAddress.trim()}>
                    {translate('Create account')}
                  </button>
                </div>
              </>
            )}

            {modal === 'password' && revealed && (
              <>
                <p className="modal-intro">
                  {translate(
                    'Use this password in your app or mail client. Open Connection settings to copy your complete Laravel configuration.',
                  )}
                </p>
                <div className="credential-box">
                  <span>{revealed.address}</span>
                  <strong>{revealed.password}</strong>
                </div>
                <div className="modal-actions">
                  <button
                    className="secondary"
                    onClick={() => void window.mailgrid.copy(revealed.password, 'Account password')}
                  >
                    {translate('Copy password')}
                  </button>
                  <button className="secondary" onClick={() => void openConnection(revealed.address)}>
                    {translate('Connection settings')}
                  </button>
                  <button
                    className="primary"
                    onClick={() => {
                      setModal(null);
                      setRevealed(null);
                    }}
                  >
                    {translate('Done')}
                  </button>
                </div>
              </>
            )}

            {modal === 'compose' && (
              <>
                <p className="modal-intro">
                  {translate('This message will be delivered only to Mail Grid mailboxes on this computer.')}
                </p>
                <div className="field-block">
                  <span className="field-label">{translate('From')}</span>
                  <ThemedSelect
                    ariaLabel={translate('From')}
                    value={composeFrom}
                    onChange={setComposeFrom}
                    options={accounts.map((e) => ({ value: e.address, label: e.address }))}
                  />
                </div>
                <label>
                  {translate('To')}
                  <input
                    value={composeTo}
                    onChange={(e) => setComposeTo(e.target.value)}
                    placeholder={translate('bob@mailgrid.test, anyone@example.com')}
                  />
                </label>
                <label>
                  {translate('Subject')}
                  <input
                    value={composeSubject}
                    onChange={(e) => setComposeSubject(e.target.value)}
                    placeholder={translate('A test email')}
                  />
                </label>
                <label>
                  {translate('Message')}
                  <textarea
                    rows={8}
                    value={composeText}
                    onChange={(e) => setComposeText(e.target.value)}
                    placeholder={translate('Write your test email…')}
                  />
                </label>
                <div className="modal-actions">
                  <button className="secondary" onClick={() => setModal(null)}>
                    {translate('Cancel')}
                  </button>
                  <button className="primary" onClick={() => void sendMessage()} disabled={busy || !composeTo.trim()}>
                    <Send size={16} />
                    {translate(' Send locally')}
                  </button>
                </div>
              </>
            )}

            {modal === 'accounts' && (
              <AccountManager
                accounts={accounts}
                onCreate={() => setModal('account')}
                onConnect={(addr) => void openConnection(addr)}
                onPassword={openPasswordChange}
                onDelete={(addr) => void removeAccount(addr)}
              />
            )}

            {modal === 'changePassword' && (
              <ChangePassword address={editingAccount} onSave={changeAccountPassword} busy={busy} key={editingAccount} />
            )}

            {modal === 'connection' && status?.restartPending && (
              <p className="restart-connection-note">
                {translate(
                  'Showing the ports currently in use. Restart the mail service to apply your saved port changes.',
                )}
              </p>
            )}

            {modal === 'connection' && (
              <ConnectionSettings
                accounts={accounts}
                address={connectionAddress}
                ports={status?.ports || settings.ports}
                framework={framework}
                onFramework={setFramework}
                onAccount={setConnectionAddress}
                onPassword={openPasswordChange}
                onCreate={() => setModal('account')}
              />
            )}

            {modal === 'settings' && (
              <SettingsPanel
                value={settings}
                onChange={setSettings}
                status={status}
                busy={busy}
                onSave={() => void saveSettings()}
                onCancel={() => setModal(null)}
                onAccounts={() => setModal('accounts')}
                onPermission={openPermission}
                onTest={() => {
                  window.mailgrid.testNotification().catch((e) => setError(errorMessage(e)));
                }}
                onRestart={() => {
                  setModal(null);
                  setAppRestartPending(true);
                  setRestartTarget('app');
                }}
              />
            )}
          </div>
        </div>
      )}

      {restartTarget && (
        <RestartPrompt
          target={restartTarget}
          busy={busy}
          updateReady={false}
          onNow={async () => {
            setBusy(true);
            try {
              if (restartTarget === 'app') {
                await window.mailgrid.relaunch();
                return;
              }
              await restartService();
              setRestartTarget(null);
              setStatus(await request('status'));
            } catch (e) {
              setError(errorMessage(e));
              setRestartTarget(null);
            } finally {
              setBusy(false);
            }
          }}
          onDismiss={() => setRestartTarget(null)}
        />
      )}

      {showUpdates && (
        <UpdatesPanel
          state={updates}
          onChange={setUpdates}
          onClose={() => setShowUpdates(false)}
          hasDraft={!!(composeTo || composeSubject || composeText)}
        />
      )}

      {showMcp && <McpPanel onClose={() => setShowMcp(false)} />}
    </div>
  );
}

export default App;
