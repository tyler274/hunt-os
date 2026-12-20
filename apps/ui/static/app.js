(() => {
  'use strict';

  const PAGE_SIZE = 30;
  const THEME_KEY = 'huntos-theme';
  const DISPLAY_MODE_KEY = 'huntos-display-mode';
  const UI_STATE_KEY = 'huntos_ui_state_v1';
  const LIVE_SYNC_INTERVAL_MS = 15000;
  const DISPLAY_MODE_ORDER = ['auto', 'compact', 'tv'];
  const DISPLAY_MODE_META = {
    auto: { short: 'Auto', full: 'Auto', icon: '◱' },
    compact: { short: 'Compact', full: 'Compact', icon: '▤' },
    tv: { short: 'TV 10ft', full: 'TV Big Picture', icon: '▣' },
  };
  const VALID_TABS = [
    'overview',
    'ledger',
    'discover',
    'watchlist',
    'apply',
    'resumes',
    'answers',
    'contracts',
    'threads',
    'prep',
    'practice',
    'workstyle',
    'swarm',
    'fundraising',
    'browser',
    'vault',
  ];
  const VALID_TAB_SET = new Set(VALID_TABS);

  const TAB_BREADCRUMBS = {
    overview: 'Command / Overview',
    swarm: 'Command / Swarm & Chat',
    ledger: 'Pipeline / Ledger',
    discover: 'Pipeline / Discover',
    watchlist: 'Pipeline / Watchlist',
    apply: 'Pipeline / Apply Queue',
    threads: 'Pipeline / Threads',
    contracts: 'Pipeline / Contracts & B2B',
    answers: 'Candidate Kit / Answer Vault',
    resumes: 'Candidate Kit / Resumes',
    prep: 'Candidate Kit / Interview Prep',
    practice: 'Candidate Kit / Practice Lab',
    workstyle: 'Candidate Kit / Work Style Assessment',
    fundraising: 'Workspace / Fundraising',
    browser: 'Workspace / Browser',
    vault: 'Workspace / Vault & Sync',
  };

  // Apply persisted theme and display mode immediately without inline scripts (CSP script-src 'self' safe).
  let initialDisplayMode = 'auto';
  try {
    const saved = localStorage.getItem(THEME_KEY);
    if (saved === 'light' || saved === 'dark') {
      document.documentElement.setAttribute('data-theme', saved);
    }
    const savedDisplay = localStorage.getItem(DISPLAY_MODE_KEY);
    if (savedDisplay && DISPLAY_MODE_ORDER.includes(savedDisplay)) {
      initialDisplayMode = savedDisplay;
    }
  } catch (_) {}

  const STATUS_META = {
    offer: { label: 'Offer', order: 0 },
    interview: { label: 'Interview', order: 1 },
    submitted: { label: 'Submitted', order: 2 },
    ready_to_submit: { label: 'Ready to Submit', order: 3 },
    action_needed: { label: 'Action Needed', order: 4 },
    already_applied_prior: { label: 'Prior Active', order: 5 },
    queued: { label: 'Queued', order: 6 },
    declined: { label: 'Declined', order: 7 },
    closed: { label: 'Closed', order: 8 },
    withdrawn: { label: 'Withdrawn', order: 9 },
  };

  const STATUS_ORDER = [
    'offer',
    'interview',
    'submitted',
    'ready_to_submit',
    'action_needed',
    'already_applied_prior',
    'queued',
    'declined',
    'closed',
    'withdrawn',
  ];

  // Mirrors `SubmittedVia::is_campaign_submission` in hunt-domain.
  const CAMPAIGN_SUBMITTED_VIA = new Set(['agent_auto', 'user_1click', 'user_submitted']);

  // Ledger filter and sort values `LedgerQuery` accepts; anything else restored from storage resets.
  const LEDGER_STATUS_FILTERS = new Set(['all', 'action_group', ...STATUS_ORDER.filter((k) => k !== 'offer' && k !== 'withdrawn')]);
  const LEDGER_SORT_KEYS = new Set(['appliedDate', 'company', 'role', 'track', 'ats', 'location', 'resume', 'status']);

  const state = {
    mode: 'static', // 'static' | 'local_live'
    demoInfo: null,
    demoCommsStep: 0,
    activeTab: 'overview',
    meta: {
      campaignName: 'Local-First Job Search Operating System',
      updatedAt: '',
      dailyGoal: 100,
    },
    applications: [],
    liveContracts: null,
    liveThreads: [],
    livePrepPacks: [],
    liveResumes: [],
    liveResumesMode: '',
    candidateAnswers: [],
    candidateAnswersSummary: null,
    answersFilters: { search: '', category: 'all', status: 'all' },
    answersCreateOpen: false,
    editingAnswerId: '',
    assessments: [],
    assessmentsSummary: null,
    assessmentCreateOpen: false,
    editingAssessmentId: '',
    hideCompletedDeadlines: false,
    b2bLeads: [],
    fundraisingFirms: [],
    fundraisingSummary: null,
    fundraisingToday: '',
    fundraisingLoaded: false,
    fundraisingFilters: { search: '', stage: 'all' },
    fundraisingDirtyIds: new Set(),
    b2bSummary: null,
    b2bFilters: { search: '', vertical: 'all', stage: 'all' },
    b2bCreateOpen: false,
    editingB2bLeadId: '',
    b2bDraftsByLeadId: new Map(),
    b2bDraftDirtyIds: new Set(),
    applyRuns: [],
    applyCapabilities: null,
    applyVaultStatus: null,
    prepModules: [],
    prepCitations: [],
    prepCitationsByKey: {},
    prepStudioSummary: null,
    prepStudioFilter: 'all',
    selectedPrepModuleId: '',
    prepStudioCreateOpen: false,
    prepGlossaryOpen: false,
    prepGlossaryQuery: '',
    prepQuizRevealState: new Map(),
    guideOpen: false,
    guideMessages: [],
    guideQuickStarts: [],
    guideInFlight: false,
    activeCiteTrigger: null,
    applyFilters: { ats: 'all', search: '' },
    applyMode: 'dry_run',
    applySelectedIds: new Set(),
    applyQueueRoles: [],
    applyQueueLoaded: false,
    applyReview: null,
    applyProfileOpen: false,
    applyProfileLoaded: false,
    applyCodeDrafts: new Map(),
    globalSearchOpen: false,
    globalSearchQuery: '',
    globalSearchKind: 'all',
    globalSearchHits: [],
    globalSearchSelectedIdx: 0,
    globalSearchDebounceTimer: null,
    globalSearchAbortController: null,
    globalSearchPrevFocus: null,
    practiceScreenshotOpen: false,
    swarmPendingPrompt: '',
    vaultEnvelopeChecked: false,
    sidebarCollapsed: false,
    mobileDrawerOpen: false,
    displayMode: initialDisplayMode,
    practiceProblems: [],
    practiceFilter: 'all',
    selectedPracticeId: '',
    practiceLang: 'python',
    practiceDrafts: new Map(),
    practiceDirty: new Set(),
    practiceHintsOpen: false,
    practiceLastRun: null,
    practiceAttempts: [],
    practiceTimerSeconds: 0,
    practiceTimerInterval: null,
    practiceScreenshot: null,
    practiceSolution: null,
    discoverResults: [],
    discoverMode: '',
    discoverQueuedKeys: new Set(),
    watchlistCompanies: [],
    watchlistPostings: [],
    watchlistSummary: null,
    watchlistMode: '',
    watchlistFilter: 'all',
    watchlistSearch: '',
    watchlistPostingFilter: 'new',
    watchlistCreateOpen: false,
    watchlistBusy: false,
    watchlistScanningIds: new Set(),
    watchlistDeleteConfirmId: '',
    watchlistStatusMsg: '',
    watchlistStatusIsError: false,
    selectedThreadId: '',
    selectedPrepOpportunityId: '',
    editingAppId: '',
    liveSyncEnabled: true,
    liveSyncTimer: null,
    liveSyncInFlight: false,
    pendingRestoreScrollY: 0,
    saveStateDebounceTimer: null,
    swarmStatus: null,
    swarmOverview: null,
    swarmOverviewPane: 'overview',
    swarmMessageFilters: { agent: '', topic: '', query: '' },
    stats: null,
    charts: null,
    vaultEnvelope: null,
    vaultUnlockedData: null,
    filters: {
      search: '',
      status: 'all',
      track: '',
      ats: '',
      company: '',
    },
    sort: { key: 'appliedDate', dir: 'desc' },
    page: 1,
    showAll: false,
  };

  const $ = (id) => document.getElementById(id);

  function esc(value) {
    return String(value ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function safeUrl(url) {
    if (typeof url !== 'string') return '';
    const trimmed = url.trim();
    return /^https?:\/\//i.test(trimmed) ? trimmed : '';
  }

  function safeConversationUrl(id) {
    if (typeof id !== 'string') return '';
    const trimmed = id.trim();
    return /^[A-Za-z0-9._-]{1,128}$/.test(trimmed) ? `conversation://${trimmed}` : '';
  }

  // --- Stateful Navigation, Persistent Drafts & Non-Destructive Live Sync ---
  function parseTabFromHash() {
    try {
      const raw = String(window.location.hash || '').replace(/^#/, '').trim();
      if (!raw) return '';
      if (raw.startsWith('tab=')) {
        const name = decodeURIComponent(raw.slice(4).split('&')[0] || '').trim();
        return VALID_TAB_SET.has(name) ? name : '';
      }
      return VALID_TAB_SET.has(raw) ? raw : '';
    } catch (_) {
      return '';
    }
  }

  function syncUrlHash(tab, pushHistory) {
    if (!VALID_TAB_SET.has(tab)) return;
    try {
      const targetHash = `#tab=${tab}`;
      if (window.location.hash === targetHash) return;
      const nextUrl = `${window.location.pathname}${window.location.search}${targetHash}`;
      if (pushHistory && window.history && typeof window.history.pushState === 'function') {
        window.history.pushState({ tab }, '', nextUrl);
      } else if (window.history && typeof window.history.replaceState === 'function') {
        window.history.replaceState({ tab }, '', nextUrl);
      }
    } catch (_) {}
  }

  function saveUiState() {
    try {
      const drafts = {};
      for (const key of state.practiceDirty) {
        const val = state.practiceDrafts.get(key);
        if (typeof val === 'string') drafts[key] = val;
      }
      const snapshot = {
        activeTab: state.activeTab,
        filters: {
          search: state.filters.search || '',
          status: state.filters.status || 'all',
          track: state.filters.track || '',
          ats: state.filters.ats || '',
          company: state.filters.company || '',
        },
        sortCol: state.sort.key || 'appliedDate',
        sortDir: state.sort.dir || 'desc',
        practiceProblemId: state.selectedPracticeId || '',
        practiceFilter: state.practiceFilter || 'all',
        practiceLang: state.practiceLang || 'python',
        practiceDrafts: drafts,
        selectedThreadId: state.selectedThreadId || '',
        selectedPrepOppId: state.selectedPrepOpportunityId || '',
        answersFilters: {
          search: state.answersFilters.search || '',
          category: state.answersFilters.category || 'all',
          status: state.answersFilters.status || 'all',
        },
        answersCreateDraft: {
          open: Boolean(state.answersCreateOpen),
          question_pattern: $('answers-new-pattern')?.value || '',
          category: $('answers-new-category')?.value || 'custom',
          status: $('answers-new-status')?.value || 'needs_input',
          answer_text: $('answers-new-text')?.value || '',
          notes: $('answers-new-notes')?.value || '',
        },
        b2bFilters: {
          search: state.b2bFilters.search || '',
          vertical: state.b2bFilters.vertical || 'all',
          stage: state.b2bFilters.stage || 'all',
        },
        b2bCreateDraft: {
          open: Boolean(state.b2bCreateOpen),
          organization: $('b2b-new-org')?.value || '',
          vertical: $('b2b-new-vertical')?.value || 'rust_systems',
          stage: $('b2b-new-stage')?.value || 'prospect',
          location: $('b2b-new-location')?.value || '',
          rate_or_retainer: $('b2b-new-rate')?.value || '',
          contact_name: $('b2b-new-contact')?.value || '',
          contact_channel: $('b2b-new-channel')?.value || '',
          pitch_angle: $('b2b-new-pitch')?.value || '',
        },
        applyFilters: {
          ats: state.applyFilters.ats || 'all',
          search: state.applyFilters.search || '',
        },
        applyMode: state.applyMode || 'dry_run',
        sidebarCollapsed: Boolean(state.sidebarCollapsed),
        displayMode: state.displayMode || 'auto',
        liveSyncEnabled: Boolean(state.liveSyncEnabled),
        scrollY: Math.max(0, Math.round(window.scrollY || 0)),
      };
      localStorage.setItem(UI_STATE_KEY, JSON.stringify(snapshot));
    } catch (_) {}
  }

  function scheduleSaveUiState(delayMs) {
    if (state.saveStateDebounceTimer) {
      clearTimeout(state.saveStateDebounceTimer);
    }
    state.saveStateDebounceTimer = setTimeout(() => {
      state.saveStateDebounceTimer = null;
      saveUiState();
    }, Number(delayMs || 180));
  }

  function restoreUiState() {
    let saved = null;
    try {
      const raw = localStorage.getItem(UI_STATE_KEY);
      if (raw) saved = JSON.parse(raw);
    } catch (_) {
      saved = null;
    }

    if (saved && typeof saved === 'object') {
      if (saved.filters && typeof saved.filters === 'object') {
        state.filters.search = typeof saved.filters.search === 'string' ? saved.filters.search : '';
        state.filters.status = LEDGER_STATUS_FILTERS.has(saved.filters.status) ? saved.filters.status : 'all';
        state.filters.track = typeof saved.filters.track === 'string' ? saved.filters.track : '';
        state.filters.ats = typeof saved.filters.ats === 'string' ? saved.filters.ats : '';
        state.filters.company = typeof saved.filters.company === 'string' ? saved.filters.company : '';
        const searchEl = $('search-input');
        if (searchEl) searchEl.value = state.filters.search;
      }
      if (LEDGER_SORT_KEYS.has(saved.sortCol)) state.sort.key = saved.sortCol;
      if (saved.sortDir === 'asc' || saved.sortDir === 'desc') state.sort.dir = saved.sortDir;
      if (typeof saved.practiceProblemId === 'string') state.selectedPracticeId = saved.practiceProblemId;
      if (['all', 'easy', 'medium', 'hard', 'custom'].includes(saved.practiceFilter)) {
        state.practiceFilter = saved.practiceFilter;
      }
      if (['python', 'rust', 'cpp'].includes(saved.practiceLang)) {
        state.practiceLang = saved.practiceLang;
      }
      if (saved.practiceDrafts && typeof saved.practiceDrafts === 'object') {
        for (const [k, v] of Object.entries(saved.practiceDrafts)) {
          if (typeof v === 'string') {
            state.practiceDrafts.set(k, v);
            state.practiceDirty.add(k);
          }
        }
      }
      if (typeof saved.selectedThreadId === 'string') state.selectedThreadId = saved.selectedThreadId;
      if (typeof saved.selectedPrepOppId === 'string') state.selectedPrepOpportunityId = saved.selectedPrepOppId;
      if (saved.answersFilters && typeof saved.answersFilters === 'object') {
        state.answersFilters.search = typeof saved.answersFilters.search === 'string' ? saved.answersFilters.search : '';
        if (['all', 'engineering', 'compliance', 'compensation', 'relocation', 'accreditation', 'motivation', 'custom'].includes(saved.answersFilters.category)) {
          state.answersFilters.category = saved.answersFilters.category;
        }
        if (['all', 'verified', 'needs_input', 'skip_always'].includes(saved.answersFilters.status)) {
          state.answersFilters.status = saved.answersFilters.status;
        }
        const aSearch = $('answers-search');
        const aCat = $('answers-category-filter');
        const aStat = $('answers-status-filter');
        if (aSearch) aSearch.value = state.answersFilters.search;
        if (aCat) aCat.value = state.answersFilters.category;
        if (aStat) aStat.value = state.answersFilters.status;
      }
      if (saved.answersCreateDraft && typeof saved.answersCreateDraft === 'object') {
        const d = saved.answersCreateDraft;
        state.answersCreateOpen = Boolean(d.open);
        const form = $('answers-create-form');
        if (form) form.classList.toggle('hidden', !state.answersCreateOpen);
        if (typeof d.question_pattern === 'string' && $('answers-new-pattern')) {
          $('answers-new-pattern').value = d.question_pattern;
        }
        if (typeof d.category === 'string' && $('answers-new-category')) {
          $('answers-new-category').value = d.category;
        }
        if (typeof d.status === 'string' && $('answers-new-status')) {
          $('answers-new-status').value = d.status;
        }
        if (typeof d.answer_text === 'string' && $('answers-new-text')) {
          $('answers-new-text').value = d.answer_text;
        }
        if (typeof d.notes === 'string' && $('answers-new-notes')) {
          $('answers-new-notes').value = d.notes;
        }
      }
      if (saved.b2bFilters && typeof saved.b2bFilters === 'object') {
        state.b2bFilters.search = typeof saved.b2bFilters.search === 'string' ? saved.b2bFilters.search : '';
        if (['all', 'legal_ai', 'boutique_law', 'gpu_compute', 'healthcare_compliance', 'rust_systems', 'other'].includes(saved.b2bFilters.vertical)) {
          state.b2bFilters.vertical = saved.b2bFilters.vertical;
        }
        if (['all', 'prospect', 'pitched', 'discovery', 'proposal', 'active_retainer', 'won', 'passed'].includes(saved.b2bFilters.stage)) {
          state.b2bFilters.stage = saved.b2bFilters.stage;
        }
        if ($('b2b-search')) $('b2b-search').value = state.b2bFilters.search;
        if ($('b2b-vertical-filter')) $('b2b-vertical-filter').value = state.b2bFilters.vertical;
        if ($('b2b-stage-filter')) $('b2b-stage-filter').value = state.b2bFilters.stage;
      }
      if (saved.b2bCreateDraft && typeof saved.b2bCreateDraft === 'object') {
        const b = saved.b2bCreateDraft;
        state.b2bCreateOpen = Boolean(b.open);
        const form = $('b2b-create-form');
        if (form) form.classList.toggle('hidden', !state.b2bCreateOpen);
        if (typeof b.organization === 'string' && $('b2b-new-org')) $('b2b-new-org').value = b.organization;
        if (typeof b.vertical === 'string' && $('b2b-new-vertical')) $('b2b-new-vertical').value = b.vertical;
        if (typeof b.stage === 'string' && $('b2b-new-stage')) $('b2b-new-stage').value = b.stage;
        if (typeof b.location === 'string' && $('b2b-new-location')) $('b2b-new-location').value = b.location;
        if (typeof b.rate_or_retainer === 'string' && $('b2b-new-rate')) $('b2b-new-rate').value = b.rate_or_retainer;
        if (typeof b.contact_name === 'string' && $('b2b-new-contact')) $('b2b-new-contact').value = b.contact_name;
        if (typeof b.contact_channel === 'string' && $('b2b-new-channel')) $('b2b-new-channel').value = b.contact_channel;
        if (typeof b.pitch_angle === 'string' && $('b2b-new-pitch')) $('b2b-new-pitch').value = b.pitch_angle;
      }
      if (saved.applyFilters && typeof saved.applyFilters === 'object') {
        if (['all', 'greenhouse', 'ashby', 'lever', 'workday', 'icims'].includes(saved.applyFilters.ats)) {
          state.applyFilters.ats = saved.applyFilters.ats;
        }
        state.applyFilters.search = typeof saved.applyFilters.search === 'string' ? saved.applyFilters.search : '';
        if ($('apply-ats-filter')) $('apply-ats-filter').value = state.applyFilters.ats;
        if ($('apply-search')) $('apply-search').value = state.applyFilters.search;
      }
      if (['dry_run', 'draft_only', 'submit_verified'].includes(saved.applyMode)) {
        state.applyMode = saved.applyMode;
        if ($('apply-mode-select')) $('apply-mode-select').value = state.applyMode;
      }
      if (typeof saved.sidebarCollapsed === 'boolean') state.sidebarCollapsed = saved.sidebarCollapsed;
      if (DISPLAY_MODE_ORDER.includes(saved.displayMode)) state.displayMode = saved.displayMode;
      if (typeof saved.liveSyncEnabled === 'boolean') state.liveSyncEnabled = saved.liveSyncEnabled;
      if (typeof saved.scrollY === 'number' && Number.isFinite(saved.scrollY) && saved.scrollY > 0) {
        state.pendingRestoreScrollY = Math.round(saved.scrollY);
      }
    }

    const hashTab = parseTabFromHash();
    const savedTab = saved && VALID_TAB_SET.has(saved.activeTab) ? saved.activeTab : '';
    const initialTab = hashTab || savedTab || 'overview';
    applySidebarUi();
    applyDisplayModeUi();
    updateThemeToggleUi();
    switchTab(initialTab, { skipHistory: true, skipSave: true, preserveScroll: true });
    syncUrlHash(initialTab, false);
    updateLiveSyncUi();
  }

  function applyDisplayModeUi() {
    const mode = DISPLAY_MODE_ORDER.includes(state.displayMode) ? state.displayMode : 'auto';
    state.displayMode = mode;
    document.body.classList.toggle('tv-mode', mode === 'tv');
    document.body.classList.toggle('compact-mode', mode === 'compact');
    document.documentElement.setAttribute('data-display-mode', mode);
    const meta = DISPLAY_MODE_META[mode] || DISPLAY_MODE_META.auto;
    const toggleBtn = $('display-mode-toggle');
    const iconEl = $('display-mode-icon');
    const labelEl = $('display-mode-label');
    const sidebarBtn = $('sidebar-display-mode-btn');
    if (iconEl) iconEl.textContent = meta.icon;
    if (labelEl) labelEl.textContent = meta.short;
    if (toggleBtn) {
      toggleBtn.classList.toggle('is-tv-active', mode === 'tv');
      toggleBtn.classList.toggle('is-compact-active', mode === 'compact');
      toggleBtn.title = `Display Mode: ${meta.full} (Shift+T to cycle Auto / Compact / TV Big Picture)`;
      toggleBtn.setAttribute('aria-label', `Display Mode: ${meta.full}. Press to cycle Auto, Compact, or TV Big Picture`);
    }
    if (sidebarBtn) {
      sidebarBtn.textContent = `Display: ${meta.full}`;
      sidebarBtn.classList.toggle('is-tv-active', mode === 'tv');
    }
  }

  function cycleDisplayMode(explicitMode) {
    let next = explicitMode;
    if (!DISPLAY_MODE_ORDER.includes(next)) {
      const idx = DISPLAY_MODE_ORDER.indexOf(state.displayMode || 'auto');
      next = DISPLAY_MODE_ORDER[(idx + 1) % DISPLAY_MODE_ORDER.length];
    }
    state.displayMode = next;
    applyDisplayModeUi();
    try { localStorage.setItem(DISPLAY_MODE_KEY, next); } catch (_) {}
    saveUiState();
  }

  function applySidebarUi() {
    const shell = $('app-shell');
    const collapseBtn = $('nav-collapse-toggle');
    if (shell) shell.classList.toggle('is-sidebar-collapsed', Boolean(state.sidebarCollapsed));
    if (collapseBtn) {
      collapseBtn.setAttribute('aria-pressed', state.sidebarCollapsed ? 'true' : 'false');
      collapseBtn.setAttribute('aria-expanded', state.sidebarCollapsed ? 'false' : 'true');
    }
  }

  function updateThemeToggleUi() {
    const isLight = document.documentElement.getAttribute('data-theme') === 'light';
    const icon = $('theme-icon');
    const btn = $('theme-toggle');
    if (icon) icon.textContent = isLight ? '☾' : '☀';
    if (btn) {
      btn.setAttribute('aria-pressed', isLight ? 'true' : 'false');
      btn.title = isLight ? 'Switch to Dark theme' : 'Switch to Light theme';
    }
    const themeColorMeta = document.querySelector('meta[name="theme-color"]');
    if (themeColorMeta) {
      themeColorMeta.setAttribute('content', isLight ? '#f5f7fc' : '#070b14');
    }
  }

  function formatLocalTimestamp(iso) {
    if (!iso) return '';
    const raw = String(iso).trim();
    if (/^\d{4}-\d{2}-\d{2}$/.test(raw)) {
      const parts = raw.split('-').map(Number);
      const localDay = new Date(parts[0], parts[1] - 1, parts[2]);
      if (Number.isFinite(localDay.getTime())) {
        try {
          return new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', year: 'numeric' }).format(localDay);
        } catch (_) {
          return raw;
        }
      }
    }
    const d = new Date(raw);
    if (!Number.isFinite(d.getTime())) return raw.slice(0, 16).replace('T', ' ');
    try {
      return new Intl.DateTimeFormat(undefined, {
        month: 'short',
        day: 'numeric',
        hour: 'numeric',
        minute: '2-digit',
        timeZoneName: 'short',
      }).format(d);
    } catch (_) {
      return d.toLocaleString();
    }
  }

  function isoToLocalDatetimeInput(iso) {
    const d = new Date(String(iso || ''));
    if (!Number.isFinite(d.getTime())) return '';
    const pad = (n) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }

  function bindTwoClickDelete(btn, onConfirm, defaultLabel) {
    const baseLabel = defaultLabel || 'Delete';
    let armed = false;
    let timer = null;
    const disarm = () => {
      armed = false;
      if (timer) {
        clearTimeout(timer);
        timer = null;
      }
      if (btn && !btn.disabled) {
        btn.textContent = baseLabel;
        btn.classList.remove('btn-confirm-delete');
      }
    };
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      if (!armed) {
        armed = true;
        btn.textContent = 'Confirm?';
        btn.classList.add('btn-confirm-delete');
        timer = setTimeout(disarm, 4000);
        return;
      }
      disarm();
      onConfirm();
    });
  }

  function appendInlineMarkdown(parent, line) {
    const text = String(line || '');
    const regex = /(\*\*[^*]+\*\*|`[^`]+`)/g;
    let last = 0;
    let match;
    while ((match = regex.exec(text)) !== null) {
      if (match.index > last) {
        parent.appendChild(document.createTextNode(text.slice(last, match.index)));
      }
      const token = match[0];
      if (token.startsWith('**') && token.endsWith('**')) {
        parent.appendChild(createEl('strong', '', token.slice(2, -2)));
      } else if (token.startsWith('`') && token.endsWith('`')) {
        parent.appendChild(createEl('code', '', token.slice(1, -1)));
      }
      last = match.index + token.length;
    }
    if (last < text.length) {
      parent.appendChild(document.createTextNode(text.slice(last)));
    }
  }

  function renderSafeMarkdownInto(container, markdownText) {
    if (!container) return;
    container.replaceChildren();
    const lines = String(markdownText || '').split('\n');
    let currentUl = null;
    for (const rawLine of lines) {
      const trimmed = rawLine.trim();
      if (!trimmed) {
        currentUl = null;
        continue;
      }
      if (/^[-*]\s+/.test(trimmed)) {
        if (!currentUl) {
          currentUl = document.createElement('ul');
          container.appendChild(currentUl);
        }
        const li = document.createElement('li');
        appendInlineMarkdown(li, trimmed.replace(/^[-*]\s+/, ''));
        currentUl.appendChild(li);
      } else {
        currentUl = null;
        const p = document.createElement('p');
        appendInlineMarkdown(p, rawLine);
        container.appendChild(p);
      }
    }
  }

  function parseStoredDraft(raw) {
    const text = String(raw || '');
    const m = text.match(/^Subject:\s*([^\r\n]+)\r?\n\r?\n([\s\S]*)$/i);
    if (m) {
      return { subject: m[1].trim(), body: m[2] };
    }
    return { subject: '', body: text };
  }

  async function copyPlainText(text) {
    if (!text) return false;
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch (_) {}
    try {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.setAttribute('readonly', '');
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      const ok = document.execCommand('copy');
      ta.remove();
      return Boolean(ok);
    } catch (_) {
      return false;
    }
  }

  function toggleSidebarCollapse() {
    state.sidebarCollapsed = !state.sidebarCollapsed;
    applySidebarUi();
    saveUiState();
  }

  function openMobileDrawer() {
    if (window.innerWidth >= 960) return;
    state.mobileDrawerOpen = true;
    const sidebar = $('app-sidebar');
    const backdrop = $('nav-drawer-backdrop');
    const toggleBtn = $('nav-drawer-toggle');
    document.body.classList.add('drawer-open');
    if (sidebar) {
      sidebar.classList.add('is-open');
      const focusTarget = sidebar.querySelector('.nav-tab.is-active, .nav-tab, button');
      if (focusTarget) focusTarget.focus();
    }
    if (backdrop) backdrop.classList.remove('hidden');
    if (toggleBtn) toggleBtn.setAttribute('aria-expanded', 'true');
  }

  function closeMobileDrawer() {
    state.mobileDrawerOpen = false;
    const sidebar = $('app-sidebar');
    const backdrop = $('nav-drawer-backdrop');
    const toggleBtn = $('nav-drawer-toggle');
    document.body.classList.remove('drawer-open');
    if (sidebar) sidebar.classList.remove('is-open');
    if (backdrop) backdrop.classList.add('hidden');
    if (toggleBtn) toggleBtn.setAttribute('aria-expanded', 'false');
  }

  function applyPendingScrollRestore() {
    const targetY = state.pendingRestoreScrollY;
    if (!targetY || targetY <= 0) return;
    state.pendingRestoreScrollY = 0;
    requestAnimationFrame(() => {
      window.scrollTo(0, targetY);
    });
  }

  function updateLiveSyncUi() {
    const btn = $('live-sync-toggle');
    if (!btn) return;
    const isLive = state.mode === 'local_live';
    btn.classList.toggle('hidden', !isLive);
    if (!isLive) return;
    btn.textContent = state.liveSyncEnabled ? 'Live Sync: ON' : 'Live Sync: OFF';
    btn.classList.toggle('is-on', state.liveSyncEnabled);
    btn.setAttribute('aria-pressed', state.liveSyncEnabled ? 'true' : 'false');
  }

  function stopLiveAutoSync() {
    if (state.liveSyncTimer) {
      clearInterval(state.liveSyncTimer);
      state.liveSyncTimer = null;
    }
  }

  function startLiveAutoSync() {
    stopLiveAutoSync();
    if (state.mode !== 'local_live' || !state.liveSyncEnabled) return;
    state.liveSyncTimer = setInterval(() => {
      if (document.visibilityState === 'visible') {
        runBackgroundLiveSync();
      }
    }, LIVE_SYNC_INTERVAL_MS);
  }

  function toggleLiveSync() {
    state.liveSyncEnabled = !state.liveSyncEnabled;
    updateLiveSyncUi();
    saveUiState();
    if (state.liveSyncEnabled) {
      startLiveAutoSync();
      runBackgroundLiveSync();
    } else {
      stopLiveAutoSync();
    }
  }

  async function runBackgroundLiveSync() {
    if (state.mode !== 'local_live' || !state.liveSyncEnabled || state.liveSyncInFlight) return;
    if (document.visibilityState !== 'visible') return;
    state.liveSyncInFlight = true;
    const savedScrollY = window.scrollY;
    try {
      const polls = [
        fetch('/api/applications', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
        fetch('/api/stats', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
        fetch('/api/contracts', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
        fetch('/api/threads', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
        fetch('/api/answers', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
        fetch('/api/assessments', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
        fetch('/api/b2b-leads', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
        fetch('/api/watchlist', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
        state.activeTab === 'swarm'
          ? fetch('/api/swarm/status', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null))
          : Promise.resolve(null),
        state.activeTab === 'apply'
          ? fetch('/api/apply/runs', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null))
          : Promise.resolve(null),
        state.activeTab === 'apply'
          ? fetch('/api/apply/vault-status', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null))
          : Promise.resolve(null),
        state.activeTab === 'apply' ? fetchApplyQueue() : Promise.resolve(null),
        state.activeTab === 'fundraising'
          ? fetch('/api/fundraising', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null))
          : Promise.resolve(null),
      ];
      const [appsRes, statsRes, contractsRes, threadsRes, answersRes, assessmentsRes, b2bRes, watchlistRes, swarmRes, applyRes, vaultStatusRes, , fundRes] = await Promise.allSettled(polls);

      if (appsRes.status === 'fulfilled' && appsRes.value) {
        const ledger = appsRes.value;
        const preStats = statsRes.status === 'fulfilled' ? statsRes.value : null;
        state.meta = {
          campaignName: ledger.campaignName || preStats?.campaignName || state.meta.campaignName,
          updatedAt: ledger.updatedAt || preStats?.updatedAt || state.meta.updatedAt,
          dailyGoal: Number(ledger.dailyGoal || preStats?.totals?.dailyGoal || state.meta.dailyGoal || 100),
        };
        state.applications = Array.isArray(ledger.applications) ? ledger.applications : [];
        state.stats = computeDashboardStats(state.applications, state.meta, preStats);
        state.charts = computeDashboardCharts(state.stats);
      }
      if (contractsRes.status === 'fulfilled' && Array.isArray(contractsRes.value)) {
        state.liveContracts = contractsRes.value;
      }
      if (threadsRes.status === 'fulfilled' && Array.isArray(threadsRes.value)) {
        state.liveThreads = threadsRes.value;
      }
      if (answersRes.status === 'fulfilled' && answersRes.value && Array.isArray(answersRes.value.answers)) {
        state.candidateAnswers = answersRes.value.answers;
        state.candidateAnswersSummary = answersRes.value.summary || null;
      }
      if (assessmentsRes.status === 'fulfilled' && assessmentsRes.value && Array.isArray(assessmentsRes.value.assessments)) {
        state.assessments = assessmentsRes.value.assessments;
        state.assessmentsSummary = assessmentsRes.value.summary || null;
      }
      if (b2bRes.status === 'fulfilled' && b2bRes.value && Array.isArray(b2bRes.value.leads)) {
        state.b2bLeads = b2bRes.value.leads;
        state.b2bSummary = b2bRes.value.summary || null;
      }
      if (watchlistRes.status === 'fulfilled' && watchlistRes.value) {
        state.watchlistCompanies = Array.isArray(watchlistRes.value.companies) ? watchlistRes.value.companies : [];
        state.watchlistPostings = Array.isArray(watchlistRes.value.postings) ? watchlistRes.value.postings : [];
        state.watchlistSummary = watchlistRes.value.summary || null;
        state.watchlistMode = watchlistRes.value.mode || '';
      }
      if (swarmRes && swarmRes.status === 'fulfilled' && swarmRes.value) {
        state.swarmStatus = swarmRes.value;
      }
      if (applyRes && applyRes.status === 'fulfilled' && applyRes.value) {
        state.applyRuns = Array.isArray(applyRes.value.runs) ? applyRes.value.runs : [];
        state.applyCapabilities = applyRes.value.capabilities || null;
      }
      if (vaultStatusRes && vaultStatusRes.status === 'fulfilled' && vaultStatusRes.value) {
        state.applyVaultStatus = vaultStatusRes.value;
      }

      // Non-destructive updates: never switch tabs, never clobber active inputs/textareas/editor drafts.
      populatePrepOpportunitySelect();
    renderPrepStudio();
      renderHeaderAndKpis();
      renderDeadlinesSection({ preserveInlineEditor: true });
      renderCharts();
      renderLedger();
      renderContracts();
      renderB2bCrmSection({ preserveInlineEditor: true });
      renderThreadsView();
      renderAnswersView({ preserveInlineEditor: true });
      renderWatchlistView();
      if (state.activeTab === 'swarm' && swarmRes && swarmRes.status === 'fulfilled' && swarmRes.value) {
        renderSwarmView();
      }
      if (state.activeTab === 'apply' && applyRes && applyRes.status === 'fulfilled' && applyRes.value) {
        renderApplyView({ preserveActiveInputs: true });
      }
      if (fundRes && fundRes.status === 'fulfilled' && fundRes.value) {
        applyFundraisingPayload(fundRes.value);
        renderFundraisingView({ preserveEditing: true });
      }

      if (Math.abs(window.scrollY - savedScrollY) > 4) {
        window.scrollTo(0, savedScrollY);
      }
    } catch (_) {
    } finally {
      state.liveSyncInFlight = false;
    }
  }

  // --- Rust WASM Engine (hunt-wasm) ----------------------------------------
  // Stats aggregation and opportunity search run in the same Rust code as the `hunt` server
  // (`hunt-ledger` + `hunt-search`), compiled to wasm32. The module only derives views from
  // ledger JSON this page already holds: no secrets, Gmail, SQLite, automation, or network.
  // If it fails to load or rejects the ledger, the JS fallback runs and the UI says so.
  const RUST_ENGINE_URL = './assets/wasm/hunt_wasm.js';
  const rustEngine = {
    status: 'loading', // 'loading' | 'active' | 'fallback'
    reason: '',
    version: '',
    loadMs: 0,
    module: null,
    ledger: null,
    ledgerSource: '',
    statsEngine: '',
  };

  function setRustEngineFallback(reason) {
    rustEngine.status = 'fallback';
    rustEngine.reason = reason;
    if (rustEngine.ledger) {
      rustEngine.ledger.free();
      rustEngine.ledger = null;
    }
    rustEngine.ledgerSource = '';
    renderEngineBadge();
  }

  async function initRustEngine() {
    const t0 = performance.now();
    try {
      if (typeof WebAssembly !== 'object') throw new Error('WebAssembly unsupported in this browser');
      const mod = await import(RUST_ENGINE_URL);
      await mod.default();
      const info = JSON.parse(mod.engineInfo());
      rustEngine.module = mod;
      rustEngine.version = info.version;
      rustEngine.loadMs = performance.now() - t0;
      rustEngine.status = 'active';
    } catch (err) {
      setRustEngineFallback(`load failed: ${err?.message || err}`);
      return;
    }
    renderEngineBadge();
  }

  const rustEngineReady = initRustEngine();

  // Loads the ledger into WASM, reusing the instance while the ledger JSON is unchanged.
  function rustLedgerFor(apps, meta) {
    if (rustEngine.status !== 'active') return null;
    const source = JSON.stringify({
      schemaVersion: 1,
      updatedAt: meta.updatedAt || '',
      dailyGoal: Number(meta.dailyGoal || 100),
      campaignName: meta.campaignName || '',
      applications: apps,
    });
    if (rustEngine.ledger && rustEngine.ledgerSource === source) return rustEngine.ledger;
    try {
      const ledger = new rustEngine.module.LedgerEngine(source);
      if (rustEngine.ledger) rustEngine.ledger.free();
      rustEngine.ledger = ledger;
      rustEngine.ledgerSource = source;
      return ledger;
    } catch (err) {
      setRustEngineFallback(`ledger rejected: ${err?.message || err}`);
      return null;
    }
  }

  function computeDashboardStats(apps, meta, pre) {
    const ledger = rustLedgerFor(apps, meta);
    if (ledger) {
      rustEngine.statsEngine = 'rust-wasm';
      document.documentElement.dataset.statsEngine = 'rust-wasm';
      renderEngineBadge();
      return JSON.parse(ledger.dashboardStatsJson(pre?.totals?.todayDate || campaignToday()));
    }
    rustEngine.statsEngine = 'js-fallback';
    document.documentElement.dataset.statsEngine = 'js-fallback';
    renderEngineBadge();
    return computeStats(apps, meta, pre);
  }

  // KPI and chart values from Rust (`DashboardCharts`), or the same shape from the JS fallback.
  function computeDashboardCharts(stats) {
    const ledger = rustLedgerFor(state.applications, state.meta);
    if (ledger) {
      try {
        return JSON.parse(ledger.chartsJson(stats?.totals?.todayDate || campaignToday()));
      } catch (err) {
        setRustEngineFallback(`charts failed: ${err?.message || err}`);
      }
    }
    return computeChartsFallback(stats);
  }

  function currentLedgerQuery() {
    const f = state.filters;
    return {
      search: f.search,
      status: f.status,
      track: f.track || null,
      ats: f.ats || null,
      company: f.company || null,
      sort: { key: state.sort.key, dir: state.sort.dir },
      page: state.page,
      pageSize: PAGE_SIZE,
      showAll: state.showAll,
    };
  }

  // Filtered, sorted and paginated ledger rows from Rust (`LedgerView`), or the JS fallback.
  function computeLedgerView() {
    const ledger = rustLedgerFor(state.applications, state.meta);
    if (ledger) {
      try {
        const view = JSON.parse(ledger.viewJson(JSON.stringify(currentLedgerQuery())));
        return { ...view, rows: view.rows.map((i) => state.applications[i]) };
      } catch (err) {
        setRustEngineFallback(`ledger view failed: ${err?.message || err}`);
      }
    }
    return ledgerViewFallback();
  }

  // Apply Queue ranking and the next safe batch from Rust (`ApplyQueueView`), or the JS fallback.
  function computeApplyQueue() {
    const ledger = rustLedgerFor(state.applications, state.meta);
    if (ledger) {
      try {
        const today = state.stats?.totals?.todayDate || campaignToday();
        return JSON.parse(ledger.applyQueueJson(JSON.stringify(currentApplyQueueQuery()), today));
      } catch (err) {
        setRustEngineFallback(`apply queue failed: ${err?.message || err}`);
      }
    }
    return applyQueueFallback();
  }

  function renderEngineBadge() {
    const badge = $('engine-badge');
    if (!badge) return;
    badge.classList.remove('engine-badge-active', 'engine-badge-fallback');
    if (rustEngine.status === 'active') {
      badge.textContent = `Rust WASM · stats, charts, filters, apply queue + search`;
      badge.title = `hunt-wasm ${rustEngine.version} loaded in ${rustEngine.loadMs.toFixed(1)}ms; dashboard stats, KPI and chart math, ledger filters, Apply Queue ranking and offline search run in Rust`;
      badge.classList.add('engine-badge-active');
    } else if (rustEngine.status === 'fallback') {
      badge.textContent = 'JS fallback · Rust WASM unavailable';
      badge.title = `Stats, charts, ledger filters, Apply Queue ranking and offline search use the reduced JavaScript fallback (${rustEngine.reason})`;
      badge.classList.add('engine-badge-fallback');
    } else {
      badge.textContent = 'Rust WASM loading…';
      badge.title = '';
    }
    document.documentElement.dataset.rustEngine = rustEngine.status;
  }

  function runRustOpportunitySearch(query, kind) {
    if (kind !== 'all' && kind !== 'opportunity') return null;
    const ledger = rustLedgerFor(state.applications, state.meta);
    if (!ledger) return null;
    const t0 = performance.now();
    let page;
    try {
      page = JSON.parse(ledger.searchJson(query, 20));
    } catch (err) {
      setRustEngineFallback(`search failed: ${err?.message || err}`);
      return null;
    }
    const statusById = new Map(state.applications.map((app) => [app.id, app.status]));
    const hits = page.hits.map((hit) => {
      const status = statusById.get(hit.id) || '';
      return { ...hit, tab: 'ledger', badge: STATUS_META[status]?.label || status };
    });
    return {
      engine: 'Rust WASM · BM25 + Vector RRF',
      took_ms: Number((performance.now() - t0).toFixed(2)),
      total: page.total,
      hits,
    };
  }

  function runOfflineSearch(query, kind) {
    const rust = runRustOpportunitySearch(query, kind);
    if (rust) return rust;
    const res = runStaticFallbackSearch(query, kind);
    return res;
  }

  // --- Global Hybrid Full-Text + Vector Search Command Palette (Cmd/Ctrl+K) -
  const GLOBAL_SEARCH_KINDS = [
    { key: 'all', label: 'All' },
    { key: 'opportunity', label: 'Applications' },
    { key: 'watchlist', label: 'Watchlist' },
    { key: 'prep_module', label: 'Prep Studio' },
    { key: 'citation', label: 'Citations' },
    { key: 'answer', label: 'Answer Vault' },
    { key: 'b2b_lead', label: 'B2B Leads' },
    { key: 'assessment', label: 'Deadlines' },
    { key: 'thread', label: 'Threads' },
    { key: 'practice', label: 'Practice Lab' },
  ];

  const GLOBAL_SEARCH_KIND_LABELS = {
    opportunity: 'Application',
    watched_company: 'Watched Company',
    discovered_posting: 'New Posting',
    prep_module: 'Prep Studio',
    citation: 'Citation',
    answer: 'Answer Vault',
    b2b_lead: 'B2B Lead',
    assessment: 'Deadline',
    thread: 'Thread',
    practice: 'Practice Lab',
  };

  const GLOBAL_SEARCH_MODE_META = {
    hybrid: { label: 'Hybrid BM25+Vec', cls: 'gsearch-mode-hybrid' },
    lexical: { label: 'Lexical', cls: 'gsearch-mode-lexical' },
    semantic: { label: 'Semantic', cls: 'gsearch-mode-semantic' },
  };

  function openGlobalSearch() {
    if (state.globalSearchOpen) return;
    state.globalSearchPrevFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    state.globalSearchOpen = true;
    closeMobileDrawer();
    $('global-search-backdrop')?.classList.remove('hidden');
    $('global-search-modal')?.classList.remove('hidden');
    document.body.classList.add('drawer-open');
    renderGlobalSearchKinds();
    const input = $('global-search-input');
    if (input) {
      input.value = state.globalSearchQuery;
      requestAnimationFrame(() => {
        input.focus();
        input.select();
      });
    }
    executeGlobalSearch();
  }

  function closeGlobalSearch() {
    if (!state.globalSearchOpen) return;
    state.globalSearchOpen = false;
    if (state.globalSearchDebounceTimer) {
      clearTimeout(state.globalSearchDebounceTimer);
      state.globalSearchDebounceTimer = null;
    }
    if (state.globalSearchAbortController) {
      state.globalSearchAbortController.abort();
      state.globalSearchAbortController = null;
    }
    $('global-search-backdrop')?.classList.add('hidden');
    $('global-search-modal')?.classList.add('hidden');
    document.body.classList.remove('drawer-open');
    if (state.globalSearchPrevFocus && typeof state.globalSearchPrevFocus.focus === 'function') {
      state.globalSearchPrevFocus.focus();
    }
    state.globalSearchPrevFocus = null;
  }

  function renderGlobalSearchKinds() {
    const wrap = $('global-search-kinds');
    if (!wrap) return;
    wrap.replaceChildren();
    for (const item of GLOBAL_SEARCH_KINDS) {
      const btn = createEl(
        'button',
        `status-pill-btn${state.globalSearchKind === item.key ? ' is-active' : ''}`,
        item.label
      );
      btn.type = 'button';
      btn.setAttribute('role', 'tab');
      btn.setAttribute('aria-selected', state.globalSearchKind === item.key ? 'true' : 'false');
      btn.addEventListener('click', () => {
        state.globalSearchKind = item.key;
        state.globalSearchSelectedIdx = 0;
        renderGlobalSearchKinds();
        executeGlobalSearch();
      });
      wrap.appendChild(btn);
    }
  }

  function scheduleGlobalSearch() {
    if (state.globalSearchDebounceTimer) {
      clearTimeout(state.globalSearchDebounceTimer);
    }
    state.globalSearchDebounceTimer = setTimeout(() => {
      state.globalSearchDebounceTimer = null;
      executeGlobalSearch();
    }, 120);
  }

  function runStaticFallbackSearch(query, kind) {
    const t0 = typeof performance !== 'undefined' ? performance.now() : Date.now();
    const q = String(query || '').trim().toLowerCase();
    const tokens = q.split(/\s+/).filter(Boolean);
    const hits = [];

    if (kind === 'all' || kind === 'opportunity') {
      for (const app of state.applications) {
        if (!app) continue;
        const haystack = [app.company, app.role, app.reqId, app.track, app.ats, app.location, app.resume, app.notes, app.status]
          .join(' ')
          .toLowerCase();
        let score = 0;
        if (!tokens.length) {
          score = app.status === 'interview' ? 3 : app.status === 'submitted' ? 2 : 1;
        } else {
          let matched = 0;
          for (const tok of tokens) {
            if (haystack.includes(tok)) matched += 1;
          }
          if (matched === 0) continue;
          score = matched / tokens.length + (haystack.includes(q) ? 1 : 0);
        }
        hits.push({
          id: app.id || `${app.company || ''}-${app.reqId || ''}`,
          kind: 'opportunity',
          title: `${app.company || 'Company'} — ${app.role || 'Role'}`,
          subtitle: [app.track, app.ats, app.location].filter(Boolean).join(' · '),
          tab: 'ledger',
          score,
          match_mode: 'lexical',
          snippet: app.notes || app.resume || app.reqId || '',
          badge: STATUS_META[app.status]?.label || app.status || '',
        });
      }
    }

    hits.sort((a, b) => b.score - a.score || a.title.localeCompare(b.title));
    const sliced = hits.slice(0, 20);
    const elapsed = (typeof performance !== 'undefined' ? performance.now() : Date.now()) - t0;
    return {
      engine: 'JS fallback · substring match',
      took_ms: Number(elapsed.toFixed(1)),
      total: hits.length,
      hits: sliced,
    };
  }

  async function executeGlobalSearch() {
    const query = String(state.globalSearchQuery || '').trim();
    const kind = state.globalSearchKind || 'all';
    const metaEl = $('global-search-engine-meta');

    if (state.mode !== 'local_live') {
      const res = runOfflineSearch(query, kind);
      state.globalSearchHits = res.hits;
      state.globalSearchSelectedIdx = 0;
      if (metaEl) {
        metaEl.textContent = `${res.engine} · ${res.took_ms}ms · ${res.total} match${res.total === 1 ? '' : 'es'}`;
      }
      renderGlobalSearchResults();
      return;
    }

    if (state.globalSearchAbortController) {
      state.globalSearchAbortController.abort();
    }
    const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
    state.globalSearchAbortController = controller;

    if (metaEl) {
      metaEl.textContent = query
        ? `Searching HuntOS hybrid index for "${truncate(query, 36)}"…`
        : 'Hybrid BM25 + Vector RRF · Showing recent & top entities…';
    }

    try {
      const url = `/api/search?q=${encodeURIComponent(query)}&kind=${encodeURIComponent(kind)}&limit=20`;
      const resp = await fetch(url, {
        cache: 'no-cache',
        signal: controller ? controller.signal : undefined,
      });
      if (!resp.ok) {
        throw new Error(`HTTP ${resp.status}`);
      }
      const data = await resp.json();
      if (controller && controller.signal.aborted) return;

      const hits = Array.isArray(data.hits) ? data.hits : [];
      state.globalSearchHits = hits;
      state.globalSearchSelectedIdx = 0;
      const total = Number(data.total ?? hits.length);
      const tookMs = data.took_ms !== undefined && data.took_ms !== null ? `${data.took_ms}ms` : '';
      const engine = data.engine || 'BM25 + Vector RRF';
      if (metaEl) {
        metaEl.textContent = [engine, tookMs, `${total} match${total === 1 ? '' : 'es'}`].filter(Boolean).join(' · ');
      }
      renderGlobalSearchResults();
    } catch (err) {
      if (err && err.name === 'AbortError') return;
      const fallback = runOfflineSearch(query, kind);
      state.globalSearchHits = fallback.hits;
      state.globalSearchSelectedIdx = 0;
      if (metaEl) {
        metaEl.textContent = `Server search unavailable · ${fallback.engine} · ${fallback.took_ms}ms · ${fallback.total} matches`;
      }
      renderGlobalSearchResults();
    }
  }

  function renderGlobalSearchResults() {
    const listEl = $('global-search-results');
    if (!listEl) return;
    listEl.replaceChildren();

    const hits = Array.isArray(state.globalSearchHits) ? state.globalSearchHits : [];
    if (!hits.length) {
      listEl.appendChild(
        createEl(
          'div',
          'vault-item',
          state.globalSearchQuery
            ? `No matches found for "${state.globalSearchQuery}" in this filter.`
            : 'Type a company, skill, ATS question, B2B lead, or coding problem to search across HuntOS.'
        )
      );
      return;
    }

    if (state.globalSearchSelectedIdx >= hits.length) state.globalSearchSelectedIdx = 0;
    if (state.globalSearchSelectedIdx < 0) state.globalSearchSelectedIdx = hits.length - 1;

    let activeEl = null;

    hits.forEach((hit, idx) => {
      const isSelected = idx === state.globalSearchSelectedIdx;
      const row = createEl('button', `gsearch-hit${isSelected ? ' is-active' : ''}`);
      row.type = 'button';
      row.setAttribute('role', 'option');
      row.setAttribute('aria-selected', isSelected ? 'true' : 'false');
      row.addEventListener('mouseenter', () => {
        if (state.globalSearchSelectedIdx !== idx) {
          state.globalSearchSelectedIdx = idx;
          listEl.querySelectorAll('.gsearch-hit').forEach((el, i) => {
            el.classList.toggle('is-active', i === idx);
            el.setAttribute('aria-selected', i === idx ? 'true' : 'false');
          });
        }
      });
      row.addEventListener('click', () => jumpToGlobalSearchHit(hit));

      const head = createEl('div', 'gsearch-hit-head');
      const left = createEl('div', 'role-meta');
      const kindKey = String(hit.kind || 'opportunity').toLowerCase();
      left.appendChild(createEl('span', 'chip', GLOBAL_SEARCH_KIND_LABELS[kindKey] || kindKey));
      if (hit.badge) left.appendChild(createEl('span', 'chip', hit.badge));
      head.appendChild(left);

      const modeKey = String(hit.match_mode || 'hybrid').toLowerCase();
      const modeMeta = GLOBAL_SEARCH_MODE_META[modeKey] || GLOBAL_SEARCH_MODE_META.hybrid;
      head.appendChild(createEl('span', `policy-badge ${modeMeta.cls}`, modeMeta.label));
      row.appendChild(head);

      row.appendChild(createEl('div', 'gsearch-hit-title', hit.title || hit.id || 'Result'));
      if (hit.subtitle) {
        row.appendChild(createEl('div', 'gsearch-hit-sub', hit.subtitle));
      }
      if (hit.snippet) {
        row.appendChild(createEl('div', 'gsearch-hit-snippet', truncate(hit.snippet, 160)));
      }

      if (isSelected) activeEl = row;
      listEl.appendChild(row);
    });

    if (activeEl && typeof activeEl.scrollIntoView === 'function') {
      activeEl.scrollIntoView({ block: 'nearest' });
    }
  }

  function jumpToGlobalSearchHit(hit) {
    if (!hit || typeof hit !== 'object') return;
    closeGlobalSearch();
    const kind = String(hit.kind || '').toLowerCase();

    if (kind === 'opportunity') {
      const matched = state.applications.find((a) => a && a.id === hit.id);
      const query = matched
        ? (matched.reqId || matched.role || matched.company || '')
        : String(hit.title || '').split('—')[0].trim();
      state.filters = { search: query, status: 'all', track: '', ats: '', company: '' };
      if ($('search-input')) $('search-input').value = query;
      state.page = 1;
      saveUiState();
      switchTab('ledger');
      renderAll();
      return;
    }

    if (kind === 'answer') {
      const matched = state.candidateAnswers.find((a) => a && a.id === hit.id);
      const q = matched?.question_pattern || hit.title || '';
      state.answersFilters = { search: q, category: 'all', status: 'all' };
      if ($('answers-search')) $('answers-search').value = q;
      if ($('answers-category-filter')) $('answers-category-filter').value = 'all';
      if ($('answers-status-filter')) $('answers-status-filter').value = 'all';
      saveUiState();
      switchTab('answers');
      renderAnswersView();
      return;
    }

    if (kind === 'b2b_lead') {
      const matched = state.b2bLeads.find((l) => l && l.id === hit.id);
      const q = matched?.organization || hit.title || '';
      state.b2bFilters = { search: q, vertical: 'all', stage: 'all' };
      if ($('b2b-search')) $('b2b-search').value = q;
      if ($('b2b-vertical-filter')) $('b2b-vertical-filter').value = 'all';
      if ($('b2b-stage-filter')) $('b2b-stage-filter').value = 'all';
      saveUiState();
      switchTab('contracts');
      renderB2bCrmSection();
      return;
    }

    if (kind === 'assessment') {
      switchTab('overview');
      renderDeadlinesSection();
      const sec = $('overview-deadlines-section');
      if (sec) requestAnimationFrame(() => sec.scrollIntoView({ behavior: 'smooth', block: 'start' }));
      return;
    }

    if (kind === 'thread') {
      if (hit.id) state.selectedThreadId = hit.id;
      saveUiState();
      switchTab('threads');
      renderThreadsView();
      return;
    }

    if (kind === 'watched_company' || kind === 'discovered_posting') {
      const matchedComp = state.watchlistCompanies.find((c) => c && c.id === hit.id);
      const matchedPost = state.watchlistPostings.find((p) => p && p.id === hit.id);
      const q = matchedComp
        ? matchedComp.name
        : matchedPost
          ? (matchedPost.req_id || matchedPost.title || matchedPost.company_name || '')
          : String(hit.title || '').split('—')[0].trim();
      state.watchlistFilter = 'all';
      state.watchlistSearch = q;
      if ($('watchlist-search')) $('watchlist-search').value = q;
      if (kind === 'discovered_posting') {
        state.watchlistPostingFilter = 'new';
        if ($('watchlist-posting-filter')) $('watchlist-posting-filter').value = 'new';
      }
      saveUiState();
      switchTab('watchlist');
      renderWatchlistView();
      return;
    }

    if (kind === 'practice') {
      state.practiceFilter = 'all';
      if (hit.id) state.selectedPracticeId = hit.id;
      state.practiceHintsOpen = false;
      saveUiState();
      switchTab('practice');
      renderPracticeView();
      if (hit.id) fetchPracticeAttempts(hit.id);
      return;
    }

    if (hit.tab && VALID_TAB_SET.has(hit.tab)) {
      if (hit.kind === 'prep_module' && hit.id) {
        state.selectedPrepModuleId = String(hit.id);
        state.prepStudioFilter = 'all';
      } else if (hit.kind === 'citation' && hit.id) {
        state.prepGlossaryOpen = true;
        state.prepGlossaryQuery = String(hit.id);
        if ($('prep-glossary-search')) $('prep-glossary-search').value = String(hit.id);
      }
      switchTab(hit.tab);
      if (hit.tab === 'prep') {
        renderPrepStudio();
      }
    }
  }

  // --- Interactive Interview Prep Studio, Cited Tooltips & Career Guide ----
  const PREP_STUDIO_FILTER_CHIPS = [
    { key: 'all', label: 'All Guides' },
    { key: 'beginner_non_stem', label: 'Beginner & Non-STEM' },
    { key: 'behavioral_star', label: 'Behavioral (STAR)' },
    { key: 'healthcare_ops', label: 'Healthcare & Ops' },
    { key: 'systems_engineering', label: 'Technical' },
  ];

  const PREP_TRACK_LABELS = {
    general_career: 'General Career',
    behavioral_star: 'Behavioral & STAR',
    healthcare_ops: 'Healthcare & Ops',
    finance_business: 'Finance & Office',
    trades_operations: 'Trades & Logistics',
    systems_engineering: 'Technical & Systems',
    custom: 'Custom',
  };

  const DEFAULT_GUIDE_QUICK_STARTS = [
    {
      id: 'walkthrough',
      label: 'Walk me through HuntOS',
      prompt: 'Walk me through HuntOS in plain English — I am new here and want to know where to start.',
    },
    {
      id: 'next-steps',
      label: 'What should I do next?',
      prompt: 'What should I do next based on my deadlines, queued applications, and study progress?',
    },
    {
      id: 'explain-ats',
      label: 'Explain ATS & resumes in plain English',
      prompt: 'Explain ATS, resumes, and voluntary demographic questions in plain English with citations.',
    },
    {
      id: 'quiz-me',
      label: 'Quiz me with cited explanations',
      prompt: 'Give me a friendly behavioral STAR interview practice question with a cited explanation.',
    },
    {
      id: 'build-guide',
      label: 'Build a study guide for a new career',
      prompt: 'Build a beginner study guide for a Medical Front Desk Coordinator role.',
    },
  ];

  function closeCitePopover() {
    const pop = $('cite-popover');
    if (pop) {
      pop.classList.add('hidden');
      pop.replaceChildren();
    }
    if (state.activeCiteTrigger) {
      state.activeCiteTrigger.setAttribute('aria-expanded', 'false');
      state.activeCiteTrigger = null;
    }
  }

  function openCitePopover(triggerBtn, citeKey, citationsByKey) {
    const pop = $('cite-popover');
    if (!pop || !triggerBtn) return;
    const map = citationsByKey && Object.keys(citationsByKey).length ? citationsByKey : state.prepCitationsByKey;
    const cite = map?.[citeKey] || state.prepCitations.find((c) => c && c.cite_key === citeKey);

    if (state.activeCiteTrigger && state.activeCiteTrigger !== triggerBtn) {
      state.activeCiteTrigger.setAttribute('aria-expanded', 'false');
    }
    state.activeCiteTrigger = triggerBtn;
    triggerBtn.setAttribute('aria-expanded', 'true');

    pop.replaceChildren();
    const head = createEl('div', 'cite-popover-head');
    const titleWrap = document.createElement('div');
    titleWrap.appendChild(createEl('div', 'cite-popover-org', cite?.source_org || 'Verified Educational Reference'));
    titleWrap.appendChild(createEl('strong', '', cite?.title || citeKey));
    head.appendChild(titleWrap);

    const closeBtn = createEl('button', 'btn btn-sm btn-ghost', '×');
    closeBtn.type = 'button';
    closeBtn.setAttribute('aria-label', 'Close citation');
    closeBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      closeCitePopover();
      triggerBtn.focus();
    });
    head.appendChild(closeBtn);
    pop.appendChild(head);

    pop.appendChild(
      createEl(
        'div',
        '',
        cite?.plain_english_note || 'Plain-English educational source supporting this guidance.'
      )
    );
    if (cite?.key_takeaway) {
      const tk = createEl('div', 'cite-popover-takeaway');
      tk.appendChild(createEl('strong', '', 'Key Takeaway: '));
      tk.appendChild(document.createTextNode(cite.key_takeaway));
      pop.appendChild(tk);
    }
    const href = safeUrl(cite?.url);
    if (href) {
      const link = createEl('a', 'link-a', `Read verified source (${cite?.source_org || 'External'}) ↗`);
      link.href = href;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      pop.appendChild(link);
    }

    pop.classList.remove('hidden');
    const rect = triggerBtn.getBoundingClientRect();
    const popRect = pop.getBoundingClientRect();
    const left = Math.max(12, Math.min(rect.left, window.innerWidth - popRect.width - 12));
    const belowTop = rect.bottom + 8;
    const top = belowTop + popRect.height <= window.innerHeight - 12
      ? belowTop
      : Math.max(12, rect.top - popRect.height - 8);
    pop.style.left = `${Math.round(left)}px`;
    pop.style.top = `${Math.round(top)}px`;
  }

  function appendCitedInlineText(parent, text, citationsByKey, citeIndexMap) {
    const tokenRe = /(\[cite:[a-z0-9_-]+\]|\*\*[^*]+\*\*|`[^`]+`|\*[^*]+\*)/gi;
    let last = 0;
    let m;
    while ((m = tokenRe.exec(text)) !== null) {
      if (m.index > last) {
        parent.appendChild(document.createTextNode(text.slice(last, m.index)));
      }
      const tok = m[0];
      if (tok.startsWith('[cite:') && tok.endsWith(']')) {
        const key = tok.slice(6, -1).trim().toLowerCase();
        if (!citeIndexMap.has(key)) {
          citeIndexMap.set(key, citeIndexMap.size + 1);
        }
        const num = citeIndexMap.get(key);
        const btn = createEl('button', 'cite-pill', `[${num}]`);
        btn.type = 'button';
        btn.setAttribute('aria-expanded', 'false');
        btn.setAttribute('aria-haspopup', 'dialog');
        btn.setAttribute('data-cite-key', key);
        const cite = (citationsByKey && citationsByKey[key]) || state.prepCitationsByKey[key];
        btn.title = cite ? `${cite.title} (${cite.source_org})` : `View citation: ${key}`;
        btn.addEventListener('click', (e) => {
          e.stopPropagation();
          if (state.activeCiteTrigger === btn && !$('cite-popover')?.classList.contains('hidden')) {
            closeCitePopover();
          } else {
            openCitePopover(btn, key, citationsByKey);
          }
        });
        btn.addEventListener('mouseenter', () => openCitePopover(btn, key, citationsByKey));
        btn.addEventListener('focus', () => openCitePopover(btn, key, citationsByKey));
        parent.appendChild(btn);
      } else if (tok.startsWith('**') && tok.endsWith('**')) {
        const strong = document.createElement('strong');
        strong.textContent = tok.slice(2, -2);
        parent.appendChild(strong);
      } else if (tok.startsWith('`') && tok.endsWith('`')) {
        const code = document.createElement('code');
        code.textContent = tok.slice(1, -1);
        parent.appendChild(code);
      } else if (tok.startsWith('*') && tok.endsWith('*')) {
        const em = document.createElement('em');
        em.textContent = tok.slice(1, -1);
        parent.appendChild(em);
      }
      last = tokenRe.lastIndex;
    }
    if (last < text.length) {
      parent.appendChild(document.createTextNode(text.slice(last)));
    }
  }

  function renderCitedMarkdownInto(container, markdownText, citationsByKey) {
    if (!container) return;
    container.replaceChildren();
    const citeIndexMap = new Map();
    const lines = String(markdownText || '').split('\n');
    let currentUl = null;
    for (const rawLine of lines) {
      const trimmed = rawLine.trim();
      if (!trimmed) {
        currentUl = null;
        continue;
      }
      if (/^[-*]\s+/.test(trimmed)) {
        if (!currentUl) {
          currentUl = document.createElement('ul');
          container.appendChild(currentUl);
        }
        const li = document.createElement('li');
        appendCitedInlineText(li, trimmed.replace(/^[-*]\s+/, ''), citationsByKey, citeIndexMap);
        currentUl.appendChild(li);
      } else {
        currentUl = null;
        const p = document.createElement('p');
        appendCitedInlineText(p, rawLine, citationsByKey, citeIndexMap);
        container.appendChild(p);
      }
    }
  }

  function showPrepStudioFeedback(message, isError) {
    const el = $('prep-studio-feedback');
    if (!el) return;
    el.textContent = String(message || '');
    el.classList.toggle('is-error', Boolean(isError));
    el.classList.remove('hidden');
  }

  async function fetchPrepStudioData() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/prep/modules', { cache: 'no-cache' });
      if (!resp.ok) return;
      const body = await resp.json();
      state.prepModules = Array.isArray(body.modules) ? body.modules : [];
      state.prepCitations = Array.isArray(body.citations) ? body.citations : [];
      state.prepCitationsByKey = body.citations_by_key && typeof body.citations_by_key === 'object'
        ? body.citations_by_key
        : {};
      state.prepStudioSummary = body.summary || null;
      if (!state.selectedPrepModuleId || !state.prepModules.some((m) => m && m.id === state.selectedPrepModuleId)) {
        state.selectedPrepModuleId = state.prepModules[0]?.id || '';
      }
      renderPrepStudio();
    } catch (_) {}
  }

  function filteredPrepModules() {
    const f = state.prepStudioFilter || 'all';
    return state.prepModules.filter((m) => {
      if (!m) return false;
      if (f === 'all') return true;
      if (f === 'beginner_non_stem') {
        return m.difficulty === 'beginner' || ['general_career', 'behavioral_star', 'healthcare_ops', 'finance_business', 'trades_operations'].includes(m.track);
      }
      return m.track === f;
    });
  }

  async function togglePrepQuizUnderstood(moduleId, questionId, understood, btn) {
    if (state.mode !== 'local_live' || !moduleId || !questionId) return;
    if (btn) btn.disabled = true;
    try {
      const resp = await fetch(`/api/prep/modules/${encodeURIComponent(moduleId)}/progress`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ question_id: questionId, understood }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || `HTTP ${resp.status}`);
      }
      if (body.module) {
        state.prepModules = state.prepModules.map((m) => (m && m.id === body.module.id ? body.module : m));
      }
      if (body.summary) {
        state.prepStudioSummary = body.summary;
      }
      renderPrepStudio();
    } catch (err) {
      showPrepStudioFeedback(`Could not save quiz progress: ${err.message || err}`, true);
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  async function submitNewPrepModule() {
    if (state.mode !== 'local_live') return;
    const title = $('prep-new-title')?.value.trim() || '';
    const track = $('prep-new-track')?.value || 'general_career';
    const difficulty = $('prep-new-difficulty')?.value || 'beginner';
    const plain_english_summary = $('prep-new-summary')?.value.trim() || '';
    const body_markdown = $('prep-new-body')?.value.trim() || '';
    const qText = $('prep-new-question')?.value.trim() || '';
    const qHint = $('prep-new-hint')?.value.trim() || '';
    const qAns = $('prep-new-answer')?.value.trim() || '';

    if (!title || !body_markdown) {
      showPrepStudioFeedback('Please enter both a study guide title and lesson notes.', true);
      return;
    }

    const quiz = qText && qAns
      ? [{ id: 'q-1', question: qText, hint: qHint, answer: qAns, citation_keys: [] }]
      : [];

    const submitBtn = $('prep-new-submit');
    if (submitBtn) {
      submitBtn.disabled = true;
      submitBtn.textContent = 'Saving…';
    }
    try {
      const resp = await fetch('/api/prep/modules', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          title,
          track,
          difficulty,
          plain_english_summary,
          body_markdown,
          quiz,
        }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || `HTTP ${resp.status}`);
      }
      state.prepStudioCreateOpen = false;
      $('prep-studio-create-panel')?.classList.add('hidden');
      $('prep-studio-create-form')?.reset();
      if (body.module?.id) {
        state.selectedPrepModuleId = body.module.id;
        state.prepStudioFilter = 'all';
      }
      showPrepStudioFeedback(`Saved custom study guide "${body.module?.title || title}" to local SQLite.`, false);
      await fetchPrepStudioData();
    } catch (err) {
      showPrepStudioFeedback(`Save failed: ${err.message || err}`, true);
    } finally {
      if (submitBtn) {
        submitBtn.disabled = false;
        submitBtn.textContent = 'Save Study Guide';
      }
    }
  }

  function renderPrepGlossary() {
    const panel = $('prep-glossary-panel');
    const listEl = $('prep-glossary-list');
    const toggleBtn = $('prep-glossary-toggle');
    if (!panel || !listEl) return;
    panel.classList.toggle('hidden', !state.prepGlossaryOpen);
    if (toggleBtn) toggleBtn.setAttribute('aria-expanded', String(Boolean(state.prepGlossaryOpen)));
    if (!state.prepGlossaryOpen) return;

    const q = String(state.prepGlossaryQuery || '').trim().toLowerCase();
    const filtered = state.prepCitations.filter((c) => {
      if (!c) return false;
      if (!q) return true;
      const blob = [c.cite_key, c.title, c.source_org, c.plain_english_note, c.key_takeaway, c.topic_tag].join(' ').toLowerCase();
      return blob.includes(q);
    });

    listEl.replaceChildren();
    if (!filtered.length) {
      listEl.appendChild(createEl('div', 'vault-item', 'No verified citations match that filter.'));
      return;
    }

    for (const c of filtered) {
      const card = createEl('article', 'prep-glossary-card');
      const meta = createEl('div', 'role-meta');
      meta.appendChild(createEl('span', 'chip', `[cite:${c.cite_key}]`));
      meta.appendChild(createEl('span', 'chip', c.topic_tag || 'reference'));
      card.appendChild(meta);
      card.appendChild(createEl('strong', '', c.title));
      card.appendChild(createEl('div', 'cite-popover-org', c.source_org));
      card.appendChild(createEl('div', '', c.plain_english_note));
      const href = safeUrl(c.url);
      if (href) {
        const link = createEl('a', 'link-a', 'Open verified source ↗');
        link.href = href;
        link.target = '_blank';
        link.rel = 'noopener noreferrer';
        card.appendChild(link);
      }
      listEl.appendChild(card);
    }
  }

  function renderPrepStudio() {
    const isLive = state.mode === 'local_live';
    const staticNote = $('prep-studio-static-note');
    const newBtn = $('prep-new-module-btn');
    const filtersEl = $('prep-studio-filters');
    const listEl = $('prep-studio-list');
    const readerEl = $('prep-studio-reader');
    const masteryLabel = $('prep-studio-mastery-label');
    const masteryBar = $('prep-studio-mastery-bar');

    if (staticNote) staticNote.classList.toggle('hidden', isLive);
    if (newBtn) newBtn.classList.toggle('hidden', !isLive);

    const avgMastery = Number(state.prepStudioSummary?.average_mastery_pct ?? 0);
    const completedMods = Number(state.prepStudioSummary?.completed_modules ?? 0);
    const totalMods = Number(state.prepStudioSummary?.total_modules ?? state.prepModules.length);
    if (masteryLabel) {
      masteryLabel.textContent = `${avgMastery}% Mastery (${completedMods}/${totalMods} guides)`;
    }
    if (masteryBar) {
      masteryBar.style.width = `${Math.max(0, Math.min(100, avgMastery))}%`;
      masteryBar.parentElement?.setAttribute('aria-valuenow', String(avgMastery));
    }

    if (filtersEl) {
      filtersEl.replaceChildren();
      for (const chip of PREP_STUDIO_FILTER_CHIPS) {
        const btn = createEl('button', `status-pill${state.prepStudioFilter === chip.key ? ' is-active' : ''}`, chip.label);
        btn.type = 'button';
        btn.setAttribute('role', 'tab');
        btn.setAttribute('aria-selected', String(state.prepStudioFilter === chip.key));
        btn.addEventListener('click', () => {
          state.prepStudioFilter = chip.key;
          renderPrepStudio();
        });
        filtersEl.appendChild(btn);
      }
    }

    renderPrepGlossary();

    if (!listEl || !readerEl) return;
    const mods = filteredPrepModules();
    listEl.replaceChildren();
    if (!mods.length) {
      listEl.appendChild(
        createEl(
          'div',
          'vault-item',
          isLive
            ? 'No study guides match this track filter yet — click "+ New Study Guide" or ask Career Guide to build one.'
            : 'Launch hunt serve or hunt demo locally to access the interactive cited study studio.'
        )
      );
      readerEl.replaceChildren();
      readerEl.appendChild(createEl('div', 'vault-item', 'Select a study guide to read plain-English notes and interactive self-check quizzes.'));
      return;
    }

    if (!mods.some((m) => m.id === state.selectedPrepModuleId)) {
      state.selectedPrepModuleId = mods[0].id;
    }

    for (const mod of mods) {
      const active = mod.id === state.selectedPrepModuleId;
      const btn = createEl('button', `prep-mod-btn${active ? ' is-active' : ''}`);
      btn.type = 'button';
      btn.setAttribute('role', 'option');
      btn.setAttribute('aria-selected', String(active));
      btn.appendChild(createEl('div', 'prep-mod-title', mod.title));
      const meta = createEl('div', 'role-meta');
      meta.appendChild(createEl('span', 'chip', PREP_TRACK_LABELS[mod.track] || mod.track));
      meta.appendChild(createEl('span', 'chip', mod.difficulty));
      meta.appendChild(createEl('span', `pill tabular ${mod.mastery_pct >= 100 ? 'pill-vault-unlocked' : ''}`, `${mod.mastery_pct}%`));
      btn.appendChild(meta);
      btn.addEventListener('click', () => {
        state.selectedPrepModuleId = mod.id;
        closeCitePopover();
        renderPrepStudio();
      });
      listEl.appendChild(btn);
    }

    const activeMod = mods.find((m) => m.id === state.selectedPrepModuleId) || mods[0];
    readerEl.replaceChildren();
    if (!activeMod) return;

    const head = createEl('div', 'app-editor-head');
    const titleWrap = document.createElement('div');
    titleWrap.appendChild(createEl('h3', '', activeMod.title));
    titleWrap.appendChild(createEl('p', 'card-desc', activeMod.plain_english_summary));
    head.appendChild(titleWrap);
    const metaBadges = createEl('div', 'inline-actions');
    metaBadges.appendChild(createEl('span', 'chip', PREP_TRACK_LABELS[activeMod.track] || activeMod.track));
    metaBadges.appendChild(createEl('span', 'pill pill-vault-unlocked tabular', `${activeMod.mastery_pct}% Mastery`));
    head.appendChild(metaBadges);
    readerEl.appendChild(head);

    const bodyEl = createEl('div', 'prep-reader-body');
    renderCitedMarkdownInto(bodyEl, activeMod.body_markdown, state.prepCitationsByKey);
    readerEl.appendChild(bodyEl);

    const quizItems = Array.isArray(activeMod.quiz) ? activeMod.quiz : [];
    const completedSet = new Set(Array.isArray(activeMod.completed_questions) ? activeMod.completed_questions : []);

    const quizHead = createEl('div', 'app-editor-head');
    quizHead.appendChild(createEl('h3', '', `Interactive Self-Check Quiz (${completedSet.size}/${quizItems.length} mastered)`));
    quizHead.appendChild(createEl('span', 'card-desc', 'Click superscript pills like [1] for verified citations'));
    readerEl.appendChild(quizHead);

    const quizList = createEl('div', 'prep-quiz-list');
    for (let idx = 0; idx < quizItems.length; idx += 1) {
      const q = quizItems[idx];
      const key = `${activeMod.id}:${q.id}`;
      const reveal = state.prepQuizRevealState.get(key) || { hint: false, answer: false };
      const understood = completedSet.has(q.id);

      const card = createEl('section', `prep-quiz-card${understood ? ' is-understood' : ''}`);
      card.appendChild(createEl('div', 'prep-quiz-q', `${idx + 1}. ${q.question}`));

      const btnRow = createEl('div', 'inline-actions');
      if (q.hint) {
        const hintBtn = createEl('button', 'btn btn-sm btn-ghost', reveal.hint ? 'Hide Hint' : 'Reveal Hint');
        hintBtn.type = 'button';
        hintBtn.addEventListener('click', () => {
          state.prepQuizRevealState.set(key, { ...reveal, hint: !reveal.hint });
          renderPrepStudio();
        });
        btnRow.appendChild(hintBtn);
      }
      const ansBtn = createEl('button', 'btn btn-sm', reveal.answer ? 'Hide Answer' : 'Reveal Cited Answer');
      ansBtn.type = 'button';
      ansBtn.addEventListener('click', () => {
        state.prepQuizRevealState.set(key, { ...reveal, answer: !reveal.answer });
        renderPrepStudio();
      });
      btnRow.appendChild(ansBtn);

      const masterBtn = createEl(
        'button',
        `btn btn-sm ${understood ? 'btn-primary' : ''}`,
        understood ? 'Understood ✓' : 'I understand this'
      );
      masterBtn.type = 'button';
      masterBtn.disabled = !isLive;
      masterBtn.addEventListener('click', () => togglePrepQuizUnderstood(activeMod.id, q.id, !understood, masterBtn));
      btnRow.appendChild(masterBtn);
      card.appendChild(btnRow);

      if (reveal.hint && q.hint) {
        const hintBox = createEl('div', 'prep-quiz-box is-hint');
        hintBox.appendChild(createEl('strong', '', 'Hint: '));
        hintBox.appendChild(document.createTextNode(q.hint));
        card.appendChild(hintBox);
      }

      if (reveal.answer) {
        const ansBox = createEl('div', 'prep-quiz-box');
        renderCitedMarkdownInto(ansBox, q.answer, state.prepCitationsByKey);
        card.appendChild(ansBox);
      }

      quizList.appendChild(card);
    }
    readerEl.appendChild(quizList);
  }

  function openGuideDrawer() {
    state.guideOpen = true;
    $('guide-drawer-backdrop')?.classList.remove('hidden');
    $('guide-drawer')?.classList.remove('hidden');
    if (!state.guideQuickStarts.length) {
      state.guideQuickStarts = DEFAULT_GUIDE_QUICK_STARTS.slice();
      if (state.mode === 'local_live') {
        fetchGuideTools();
      }
    }
    if (!state.guideMessages.length) {
      state.guideMessages.push({
        role: 'assistant',
        reply:
          'Hi! I am your **HuntOS Career Guide**. Whether you are brand-new to online job applications or preparing for a specialized interview, click any quick-start button above or ask me a question in plain English—I can walk you through the app, explain terms with verified citations [cite:ats-keywords] [cite:star-method], or build a custom study guide for any career!',
        tool_calls: [],
        ui_actions: [
          { type: 'navigate', tab: 'prep', label: 'Go to Interview Prep →', reason: 'Start reading plain-English study guides.' },
        ],
        citations_by_key: state.prepCitationsByKey,
      });
    }
    renderGuideDrawer();
    const input = $('guide-chat-input');
    if (input) requestAnimationFrame(() => input.focus());
  }

  function closeGuideDrawer() {
    state.guideOpen = false;
    closeCitePopover();
    $('guide-drawer-backdrop')?.classList.add('hidden');
    $('guide-drawer')?.classList.add('hidden');
  }

  async function fetchGuideTools() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/guide/tools', { cache: 'no-cache' });
      if (!resp.ok) return;
      const body = await resp.json();
      if (Array.isArray(body.quick_starts) && body.quick_starts.length) {
        state.guideQuickStarts = body.quick_starts;
        renderGuideDrawer();
      }
    } catch (_) {}
  }

  function renderGuideDrawer() {
    const qsEl = $('guide-quick-starts');
    const logEl = $('guide-messages');
    const sendBtn = $('guide-chat-send');
    if (sendBtn) {
      sendBtn.disabled = state.guideInFlight;
      sendBtn.textContent = state.guideInFlight ? 'Thinking…' : 'Ask';
    }

    if (qsEl) {
      qsEl.replaceChildren();
      const prompts = state.guideQuickStarts.length ? state.guideQuickStarts : DEFAULT_GUIDE_QUICK_STARTS;
      for (const item of prompts) {
        const chip = createEl('button', 'guide-quick-chip', item.label);
        chip.type = 'button';
        chip.disabled = state.guideInFlight;
        chip.addEventListener('click', () => sendGuideMessage(item.prompt));
        qsEl.appendChild(chip);
      }
    }

    if (!logEl) return;
    logEl.replaceChildren();
    for (const msg of state.guideMessages) {
      const bubble = createEl('article', `guide-bubble${msg.role === 'user' ? ' is-user' : ''}`);
      if (msg.role === 'user') {
        bubble.appendChild(createEl('div', '', msg.text));
      } else {
        const tools = Array.isArray(msg.tool_calls) ? msg.tool_calls : [];
        if (tools.length) {
          const toolRow = createEl('div', 'guide-tool-pills');
          for (const tc of tools) {
            const pill = createEl('span', 'guide-tool-pill', `Used tool: ${tc.tool}`);
            if (tc.summary) pill.title = String(tc.summary);
            toolRow.appendChild(pill);
          }
          bubble.appendChild(toolRow);
        }

        const bodyEl = createEl('div', 'prep-reader-body');
        renderCitedMarkdownInto(bodyEl, msg.reply || '', msg.citations_by_key || state.prepCitationsByKey);
        bubble.appendChild(bodyEl);

        const actions = Array.isArray(msg.ui_actions) ? msg.ui_actions : [];
        if (actions.length) {
          const actRow = createEl('div', 'guide-action-row');
          for (const act of actions) {
            if (act && act.type === 'navigate' && act.tab && VALID_TAB_SET.has(act.tab)) {
              const navBtn = createEl('button', 'btn btn-sm btn-primary', act.label || `Go to ${act.tab} →`);
              navBtn.type = 'button';
              if (act.reason) navBtn.title = String(act.reason);
              navBtn.addEventListener('click', () => {
                switchTab(act.tab);
                closeGuideDrawer();
              });
              actRow.appendChild(navBtn);
            }
          }
          if (actRow.childNodes.length) {
            bubble.appendChild(actRow);
          }
        }
      }
      logEl.appendChild(bubble);
    }
    logEl.scrollTop = logEl.scrollHeight;
  }

  async function sendGuideMessage(rawText) {
    const text = String(rawText || '').trim();
    if (!text || state.guideInFlight) return;
    state.guideMessages.push({ role: 'user', text });
    if ($('guide-chat-input')) $('guide-chat-input').value = '';
    state.guideInFlight = true;
    renderGuideDrawer();

    if (state.mode !== 'local_live') {
      state.guideInFlight = false;
      state.guideMessages.push({
        role: 'assistant',
        reply:
          'You are viewing HuntOS in **Static Read-Only Mode**. Launch `hunt serve` or `hunt demo` locally to run live tool calls that inspect your deadlines, search your workspace, and save new cited study guides into SQLite.',
        tool_calls: [{ tool: 'navigate_app', summary: 'Static mode walkthrough' }],
        ui_actions: [
          { type: 'navigate', tab: 'overview', label: 'Go to Overview →', reason: 'View pipeline overview' },
          { type: 'navigate', tab: 'prep', label: 'Go to Interview Prep →', reason: 'Open Interview Prep' },
        ],
        citations_by_key: state.prepCitationsByKey,
      });
      renderGuideDrawer();
      return;
    }

    try {
      const resp = await fetch('/api/guide/chat', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ message: text }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || `HTTP ${resp.status}`);
      }
      if (body.citations_by_key && typeof body.citations_by_key === 'object') {
        state.prepCitationsByKey = { ...state.prepCitationsByKey, ...body.citations_by_key };
      }
      state.guideMessages.push({
        role: 'assistant',
        reply: body.reply || 'Here is your next step.',
        tool_calls: Array.isArray(body.tool_calls) ? body.tool_calls : [],
        ui_actions: Array.isArray(body.ui_actions) ? body.ui_actions : [],
        citations_by_key: body.citations_by_key || state.prepCitationsByKey,
      });
      if (body.created_module?.id) {
        state.selectedPrepModuleId = body.created_module.id;
        state.prepStudioFilter = 'all';
        await fetchPrepStudioData();
      }
    } catch (err) {
      state.guideMessages.push({
        role: 'assistant',
        reply: `Could not reach Career Guide: ${err.message || err}`,
        tool_calls: [],
        ui_actions: [],
        citations_by_key: state.prepCitationsByKey,
      });
    } finally {
      state.guideInFlight = false;
      renderGuideDrawer();
    }
  }

  // --- Native Browser Apply Queue & Orchestrator ---------------------------
  const APPLY_MODE_LABELS = {
    dry_run: 'Dry Run Preflight',
    draft_only: 'Fill Drafts Only',
    submit_verified: 'Submit Verified Clean',
  };

  const APPLY_ITEM_STATUS_META = {
    confirmed: { label: 'Confirmed ✓', cls: 'apply-st-confirmed' },
    code_required: { label: 'Code Required', cls: 'apply-st-code_required' },
    needs_input: { label: 'Needs Input', cls: 'apply-st-needs_input' },
    bot_check: { label: 'Bot Check — Manual', cls: 'apply-st-bot_check' },
    preflight_blocked: { label: 'Preflight Blocked', cls: 'apply-st-preflight_blocked' },
    drafted: { label: 'Drafted', cls: 'apply-st-drafted' },
    running: { label: 'Running', cls: 'apply-st-running' },
    pending: { label: 'Pending', cls: 'apply-st-pending' },
    failed: { label: 'Failed', cls: 'apply-st-failed' },
    cancelled: { label: 'Cancelled', cls: 'apply-st-cancelled' },
  };

  function showApplyFeedback(message, isError) {
    const el = $('apply-feedback');
    if (!el) return;
    el.textContent = String(message || '');
    el.classList.toggle('is-error', Boolean(isError));
    el.classList.remove('hidden');
  }

  function parseMissingQuestions(item) {
    if (!item) return [];
    if (Array.isArray(item.missing_questions)) {
      return item.missing_questions.map((q) => String(q || '').trim()).filter(Boolean);
    }
    if (typeof item.missing_questions_json === 'string' && item.missing_questions_json.trim()) {
      try {
        const parsed = JSON.parse(item.missing_questions_json);
        if (Array.isArray(parsed)) {
          return parsed.map((q) => String(q || '').trim()).filter(Boolean);
        }
      } catch (_) {}
    }
    return [];
  }

  function normalizeApplyRun(raw) {
    if (!raw || typeof raw !== 'object') return null;
    const base = raw.run && typeof raw.run === 'object' ? raw.run : raw;
    const items = Array.isArray(raw.items) ? raw.items : Array.isArray(base.items) ? base.items : [];
    return {
      id: String(base.id || ''),
      mode: String(base.mode || 'dry_run'),
      status: String(base.status || 'created'),
      total_items: Number(base.total_items ?? items.length),
      confirmed_count: Number(base.confirmed_count ?? items.filter((i) => i?.status === 'confirmed').length),
      paused_count: Number(
        base.paused_count ??
          items.filter((i) => ['code_required', 'needs_input', 'bot_check'].includes(String(i?.status || ''))).length
      ),
      failed_count: Number(
        base.failed_count ??
          items.filter((i) => ['failed', 'preflight_blocked'].includes(String(i?.status || ''))).length
      ),
      created_at: base.created_at || '',
      updated_at: base.updated_at || '',
      items,
    };
  }

  async function fetchApplyVaultStatus() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/apply/vault-status', { cache: 'no-cache' });
      if (!resp.ok) return;
      state.applyVaultStatus = await resp.json();
      renderApplyVaultBar();
    } catch (_) {}
  }

  async function fetchApplyRuns() {
    if (state.mode !== 'local_live') return;
    try {
      const [runsResp, vaultResp] = await Promise.allSettled([
        fetch('/api/apply/runs', { cache: 'no-cache' }),
        fetch('/api/apply/vault-status', { cache: 'no-cache' }),
        fetchApplyQueue(),
      ]);
      if (runsResp.status === 'fulfilled' && runsResp.value.ok) {
        const body = await runsResp.value.json();
        state.applyRuns = Array.isArray(body.runs) ? body.runs : [];
        state.applyCapabilities = body.capabilities || null;
      }
      if (vaultResp.status === 'fulfilled' && vaultResp.value.ok) {
        state.applyVaultStatus = await vaultResp.value.json();
      }
      renderApplyView();
    } catch (_) {}
  }

  async function fetchApplyProfile() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/apply/profile', { cache: 'no-cache' });
      if (!resp.ok) return;
      const body = await resp.json();
      const p = body.profile && typeof body.profile === 'object' ? body.profile : {};
      state.applyProfileLoaded = true;
      if ($('apply-prof-first')) $('apply-prof-first').value = p.first_name || '';
      if ($('apply-prof-last')) $('apply-prof-last').value = p.last_name || '';
      if ($('apply-prof-email')) $('apply-prof-email').value = p.email || '';
      if ($('apply-prof-phone')) $('apply-prof-phone').value = p.phone || '';
      if ($('apply-prof-location')) $('apply-prof-location').value = p.location || '';
      if ($('apply-prof-start')) $('apply-prof-start').value = p.earliest_start || '';
      if ($('apply-prof-linkedin')) $('apply-prof-linkedin').value = p.linkedin_url || '';
      if ($('apply-prof-github')) $('apply-prof-github').value = p.github_url || '';
      if ($('apply-prof-website')) $('apply-prof-website').value = p.website_url || '';
      if ($('apply-prof-work-auth')) $('apply-prof-work-auth').checked = p.work_authorized !== false;
      if ($('apply-prof-sponsorship')) $('apply-prof-sponsorship').checked = Boolean(p.requires_sponsorship);
    } catch (_) {}
  }

  async function saveApplyProfile() {
    if (state.mode !== 'local_live') return;
    const saveBtn = $('apply-prof-save');
    const payload = {
      first_name: $('apply-prof-first')?.value.trim() || '',
      last_name: $('apply-prof-last')?.value.trim() || '',
      email: $('apply-prof-email')?.value.trim() || '',
      phone: $('apply-prof-phone')?.value.trim() || '',
      location: $('apply-prof-location')?.value.trim() || '',
      earliest_start: $('apply-prof-start')?.value.trim() || '',
      linkedin_url: $('apply-prof-linkedin')?.value.trim() || '',
      github_url: $('apply-prof-github')?.value.trim() || '',
      website_url: $('apply-prof-website')?.value.trim() || '',
      work_authorized: Boolean($('apply-prof-work-auth')?.checked),
      requires_sponsorship: Boolean($('apply-prof-sponsorship')?.checked),
    };

    for (const [label, urlVal] of [['LinkedIn URL', payload.linkedin_url], ['GitHub URL', payload.github_url], ['Website URL', payload.website_url]]) {
      if (urlVal && !safeUrl(urlVal)) {
        showApplyFeedback(`${label} must start with http:// or https://.`, true);
        return;
      }
    }

    if (saveBtn) {
      saveBtn.disabled = true;
      saveBtn.textContent = 'Saving…';
    }
    try {
      const resp = await fetch('/api/apply/profile', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      state.applyProfileOpen = false;
      $('apply-profile-panel')?.classList.add('hidden');
      $('apply-profile-toggle')?.setAttribute('aria-expanded', 'false');
      showApplyFeedback('Saved local candidate profile to profile.local.json (never published).', false);
      await fetchApplyRuns();
    } catch (err) {
      showApplyFeedback(`Failed to save profile: ${err.message || err}`, true);
    } finally {
      if (saveBtn) {
        saveBtn.disabled = false;
        saveBtn.textContent = 'Save Local Profile';
      }
    }
  }

  // Apply Queue ATS filter keys mapped to `AtsPlatform` names.
  const APPLY_ATS_PLATFORMS = {
    greenhouse: 'Greenhouse',
    ashby: 'Ashby',
    lever: 'Lever',
    workday: 'Workday',
    icims: 'iCIMS',
  };

  function currentApplyQueueQuery() {
    const f = state.applyFilters;
    return {
      search: String(f.search || ''),
      ats: APPLY_ATS_PLATFORMS[f.ats] || null,
      selected: Array.from(state.applySelectedIds),
      verdicts: state.applyQueueRoles,
    };
  }

  // JS fallback for `ApplyQueueView` (used only when the Rust WASM engine is unavailable).
  function applyQueueFallback() {
    const q = currentApplyQueueQuery();
    const needle = q.search.trim().toLowerCase();
    const verdicts = new Map(q.verdicts.map((v) => [v.opportunity_id, v]));
    const READINESS_ORDER = { verified: 0, unchecked: 1, pending: 2 };
    const readinessOf = (v) => (!v ? 'pending' : v.resume_verified ? 'verified' : 'unchecked');
    const matching = [];
    state.applications.forEach((a, row) => {
      if (!['queued', 'ready_to_submit', 'action_needed'].includes(a.status)) return;
      if (q.ats && a.ats !== q.ats) return;
      const blob = [a.company, a.role, a.reqId, a.ats, a.location, a.resume, a.track].join(' ').toLowerCase();
      if (needle && !blob.includes(needle)) return;
      matching.push(row);
    });
    const selectedRows = state.applications
      .map((a, row) => (state.applySelectedIds.has(a.id) && !matching.includes(row) ? row : -1))
      .filter((row) => row >= 0);
    const ready = [];
    const blocked = [];
    for (const row of selectedRows.concat(matching)) {
      const id = state.applications[row].id;
      const v = verdicts.get(id);
      const selected = state.applySelectedIds.has(id);
      if (v && v.eligible === false) {
        blocked.push({ row, selected, reason: v.reason || '', nextAction: v.next_action || '' });
      } else {
        ready.push({ row, readiness: readinessOf(v), selected });
      }
    }
    ready.sort((a, b) => Number(b.selected) - Number(a.selected) || READINESS_ORDER[a.readiness] - READINESS_ORDER[b.readiness]);

    const { remaining } = dailyGoalProgress();
    let suggestion = { outcome: 'no_eligible_roles' };
    if (remaining <= 0) {
      suggestion = { outcome: 'goal_reached' };
    } else {
      const passing = matching
        .map((row) => ({ row, v: verdicts.get(state.applications[row].id) }))
        .filter(({ v }) => v && v.eligible === true)
        .map(({ row, v }) => ({ row, readiness: readinessOf(v), ats: state.applications[row].ats }));
      let ats = q.ats;
      if (!ats) {
        const counts = new Map();
        for (const p of passing) {
          const c = counts.get(p.ats) || { verified: 0, total: 0 };
          c.total += 1;
          if (p.readiness === 'verified') c.verified += 1;
          counts.set(p.ats, c);
        }
        let best = null;
        for (const [name, c] of counts) {
          if (!best || c.verified > best.verified || (c.verified === best.verified && c.total > best.total)) {
            best = c;
            ats = name;
          }
        }
      }
      const picks = passing
        .filter((p) => p.ats === ats)
        .sort((a, b) => READINESS_ORDER[a.readiness] - READINESS_ORDER[b.readiness])
        .slice(0, remaining);
      if (picks.length) {
        suggestion = {
          outcome: 'batch',
          ats,
          rows: picks.map((p) => p.row),
          verified: picks.filter((p) => p.readiness === 'verified').length,
          remaining,
        };
      }
    }
    return { matching: matching.length, ready, blocked, suggestion };
  }

  /** One definition of today's progress, shared by Overview and Apply Queue. */
  function dailyGoalProgress() {
    const t = (state.stats && state.stats.totals) || {};
    const goal = Math.max(1, Number(t.dailyGoal || 100));
    const confirmed = Math.max(0, Number(t.submittedToday || 0));
    return {
      goal,
      confirmed,
      remaining: Math.max(0, goal - confirmed),
      pct: Math.min(100, Math.round((confirmed / goal) * 100)),
      date: t.todayDate || '',
    };
  }

  function selectedApplyIds() {
    return Array.from(state.applySelectedIds);
  }

  function applySelectionKey(ids, mode) {
    return `${mode}\u001f${ids.join('\u001e')}`;
  }

  function currentApplyMode() {
    return $('apply-mode-select')?.value || state.applyMode || 'dry_run';
  }

  /** A review only authorizes the exact IDs and mode it was issued for. */
  function applyReviewIsCurrent() {
    const r = state.applyReview;
    if (!r || !r.token || r.blockedCount > 0) return false;
    return r.key === applySelectionKey(selectedApplyIds(), currentApplyMode());
  }

  function invalidateApplyReview() {
    state.applyReview = null;
  }

  async function fetchApplyQueue() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/apply/queue', { cache: 'no-cache' });
      if (!resp.ok) return;
      const body = await resp.json();
      state.applyQueueRoles = Array.isArray(body.roles) ? body.roles : [];
      state.applyQueueLoaded = true;
    } catch (_) {}
  }

  /** Stages (never launches) the batch `ApplyQueueView.suggestion` proposes. */
  function suggestSafeApplyBatch() {
    const { suggestion } = computeApplyQueue();
    if (suggestion.outcome === 'goal_reached') {
      showApplyFeedback('Daily goal reached for this campaign day; no batch suggested.', true);
      return;
    }
    if (!state.applyQueueLoaded) {
      showApplyFeedback('Pre-flight verdicts have not loaded yet; refresh and try again.', true);
      return;
    }
    const rows = suggestion.outcome === 'batch' ? suggestion.rows : [];
    state.applySelectedIds = new Set(rows.map((i) => state.applications[i].id));
    invalidateApplyReview();
    renderApplyCandidates();
    if (rows.length) {
      showApplyFeedback(
        `Suggested ${rows.length} ${suggestion.ats} role(s) (${suggestion.verified} with verified PDFs), capped at ${suggestion.remaining} remaining today. Review the batch before anything runs.`,
        false
      );
    } else {
      showApplyFeedback('No gate-passing roles match the current filters.', true);
    }
  }

  async function reviewApplyBatch() {
    if (state.mode !== 'local_live') return;
    const ids = selectedApplyIds();
    if (!ids.length) {
      showApplyFeedback('Select at least one role before reviewing a batch.', true);
      return;
    }
    const mode = currentApplyMode();
    const reviewBtn = $('apply-review-btn');
    if (reviewBtn) {
      reviewBtn.disabled = true;
      reviewBtn.textContent = 'Reviewing…';
    }
    try {
      const resp = await fetch('/api/apply/review', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ opportunity_ids: ids, mode }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      state.applyReview = {
        key: applySelectionKey(ids, mode),
        ids,
        mode,
        token: typeof body.review_token === 'string' ? body.review_token : '',
        items: Array.isArray(body.items) ? body.items : [],
        blockedCount: Number(body.blocked_count || 0),
        today: body.today || '',
      };
      if (state.applyReview.blockedCount > 0) {
        showApplyFeedback(
          `${state.applyReview.blockedCount} reviewed role(s) are blocked. Remove them before approving.`,
          true
        );
      } else {
        showApplyFeedback(`Reviewed ${ids.length} role(s). Check every requisition ID, then approve.`, false);
      }
    } catch (err) {
      invalidateApplyReview();
      showApplyFeedback(`Batch review failed: ${err.message || err}`, true);
    } finally {
      if (reviewBtn) reviewBtn.textContent = 'Review Batch';
      renderApplyCandidates();
    }
  }

  async function createAndLaunchApplyBatch() {
    if (state.mode !== 'local_live') return;
    if (!applyReviewIsCurrent()) {
      invalidateApplyReview();
      renderApplyCandidates();
      showApplyFeedback('Selection or mode changed since review. Review the batch again before approving.', true);
      return;
    }
    const { ids, mode, token } = state.applyReview;
    const launchBtn = $('apply-launch-btn');
    if (launchBtn) {
      launchBtn.disabled = true;
      launchBtn.textContent = 'Launching Batch…';
    }

    try {
      const createResp = await fetch('/api/apply/runs', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ opportunity_ids: ids, mode, review_token: token }),
      });
      const createBody = await createResp.json().catch(() => ({}));
      if (!createResp.ok) {
        invalidateApplyReview();
        throw new Error(createBody.error || createBody.message || `HTTP ${createResp.status}`);
      }
      const createdRun = normalizeApplyRun(createBody.run || createBody);
      const runId = createdRun?.id || '';
      if (!runId) {
        throw new Error('Backend did not return a run ID.');
      }

      const startResp = await fetch(`/api/apply/runs/${encodeURIComponent(runId)}/start`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({}),
      });
      const startBody = await startResp.json().catch(() => ({}));
      if (!startResp.ok) {
        throw new Error(startBody.error || startBody.message || `HTTP ${startResp.status}`);
      }

      state.applySelectedIds.clear();
      invalidateApplyReview();
      showApplyFeedback(
        `Created and launched batch ${runId} (${APPLY_MODE_LABELS[mode] || mode}) with ${ids.length} role(s).`,
        false
      );
      await fetchApplyRuns();
    } catch (err) {
      showApplyFeedback(`Batch launch failed: ${err.message || err}`, true);
      await fetchApplyRuns();
    } finally {
      if (launchBtn) launchBtn.textContent = 'Approve & Launch Reviewed Batch';
      renderApplyCandidates();
    }
  }

  async function startOrResumeApplyRun(runId, btn) {
    if (state.mode !== 'local_live' || !runId) return;
    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Starting…';
    }
    try {
      const resp = await fetch(`/api/apply/runs/${encodeURIComponent(runId)}/start`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({}),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      showApplyFeedback(`Triggered Start / Resume on batch ${runId}.`, false);
      await fetchApplyRuns();
    } catch (err) {
      showApplyFeedback(`Start / Resume failed: ${err.message || err}`, true);
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Start / Resume';
      }
    }
  }

  async function provideApplyVerificationCode(runId, itemId, code, btn) {
    if (state.mode !== 'local_live' || !runId || !itemId) return;
    const trimmed = String(code || '').trim();
    if (!/^[A-Za-z0-9]{4,12}$/.test(trimmed)) {
      showApplyFeedback('Enter a valid 4–12 character alphanumeric verification code.', true);
      return;
    }
    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Submitting…';
    }
    try {
      const resp = await fetch(`/api/apply/runs/${encodeURIComponent(runId)}/provide-code`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ item_id: itemId, code: trimmed }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      state.applyCodeDrafts.delete(itemId);
      showApplyFeedback(`Submitted verification code for item ${itemId} and resumed batch ${runId}.`, false);
      await fetchApplyRuns();
    } catch (err) {
      showApplyFeedback(`Code submission failed: ${err.message || err}`, true);
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Submit Code & Resume';
      }
    }
  }

  async function cancelApplyRun(runId, btn) {
    if (state.mode !== 'local_live' || !runId) return;
    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Cancelling…';
    }
    try {
      const resp = await fetch(`/api/apply/runs/${encodeURIComponent(runId)}/cancel`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({}),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      showApplyFeedback(`Cancelled apply batch ${runId}.`, false);
      await fetchApplyRuns();
    } catch (err) {
      showApplyFeedback(`Cancel failed: ${err.message || err}`, true);
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Cancel';
      }
    }
  }

  function jumpAddMissingQuestionToAnswerVault(questionText) {
    const pattern = String(questionText || '').trim();
    state.answersCreateOpen = true;
    switchTab('answers');
    const form = $('answers-create-form');
    if (form) form.classList.remove('hidden');
    if ($('answers-new-pattern')) $('answers-new-pattern').value = pattern;
    if ($('answers-new-status')) $('answers-new-status').value = 'needs_input';
    saveUiState();
    showAnswersFeedback(`Pre-filled missing ATS question from Apply Queue — enter your verified answer and save.`, false);
    const ansText = $('answers-new-text');
    if (ansText) {
      requestAnimationFrame(() => ansText.focus());
    }
  }

  function renderApplyCapabilitiesStrip() {
    const strip = $('apply-capabilities-strip');
    if (!strip) return;
    strip.replaceChildren();

    const cap = state.applyCapabilities || {};
    const pwReady = Boolean(cap.playwright_available);
    strip.appendChild(
      createEl(
        'span',
        `pill ${pwReady ? 'swarm-pill-connected' : 'swarm-pill-warn'}`,
        pwReady ? 'Playwright: Ready' : 'Playwright: Dry-Run Only — pip install playwright'
      )
    );

    const profReady = Boolean(cap.profile_configured);
    strip.appendChild(
      createEl(
        'span',
        `pill ${profReady ? 'pill-vault-unlocked' : 'swarm-pill-warn'}`,
        profReady ? 'Candidate Profile: Configured' : 'Candidate Profile: Setup Needed'
      )
    );

    const verifiedCount = Number(
      cap.verified_answers_count ??
        state.candidateAnswersSummary?.verified ??
        state.candidateAnswers.filter((a) => String(a?.status || '').toLowerCase() === 'verified').length
    );
    strip.appendChild(createEl('span', 'pill swarm-pill-connected tabular', `Verified Answers: ${verifiedCount} ready`));
    strip.appendChild(
      createEl('span', 'safety-pill-amber', 'Local SQLite + profile.local.json — never published to GitHub Pages')
    );
  }

  const APPLY_SUPPORTED_ATS_LABELS = [
    { key: 'greenhouse', label: 'Greenhouse' },
    { key: 'ashby', label: 'Ashby' },
    { key: 'lever', label: 'Lever' },
    { key: 'workday', label: 'Workday' },
    { key: 'icims', label: 'iCIMS' },
  ];

  const BW_UNLOCK_CMD = 'bw login && export BW_SESSION="$(bw unlock --raw)"';

  function renderApplyVaultBar() {
    const bar = $('apply-vault-bar');
    if (!bar) return;
    bar.replaceChildren();

    const vs = state.applyVaultStatus && typeof state.applyVaultStatus === 'object' ? state.applyVaultStatus : null;
    const rawStatus = String(vs?.status || 'unavailable').toLowerCase();
    const installed = Boolean(vs?.installed);
    const unlockCmd = String(vs?.unlock_command || BW_UNLOCK_CMD);

    const left = createEl('div', 'apply-vault-left');

    let pillText = 'Bitwarden: Checking…';
    let pillCls = 'pill apply-vault-pill-unavailable';
    if (vs) {
      if (rawStatus === 'unlocked') {
        pillText = 'Bitwarden Vault: Unlocked';
        pillCls = 'pill apply-vault-pill-unlocked';
      } else if (rawStatus === 'locked') {
        pillText = 'Bitwarden Vault: Locked';
        pillCls = 'pill apply-vault-pill-locked';
      } else if (rawStatus === 'unauthenticated') {
        pillText = 'Bitwarden Vault: Unauthenticated';
        pillCls = 'pill apply-vault-pill-locked';
      } else {
        pillText = installed ? 'Bitwarden Vault: Unavailable' : 'Bitwarden CLI: Not Installed';
        pillCls = 'pill apply-vault-pill-unavailable';
      }
    }
    const statusPill = createEl('span', pillCls, pillText);
    if (vs?.hint) statusPill.title = String(vs.hint);
    left.appendChild(statusPill);

    if (rawStatus !== 'unlocked') {
      const cmdEl = createEl('code', 'apply-vault-cmd', unlockCmd);
      left.appendChild(cmdEl);

      const copyBtn = createEl('button', 'btn btn-sm btn-ghost', 'Copy Unlock Cmd');
      copyBtn.type = 'button';
      copyBtn.addEventListener('click', async () => {
        const ok = await copyPlainText(unlockCmd);
        if (ok) {
          copyBtn.textContent = 'Copied!';
          showApplyFeedback('Copied Bitwarden CLI unlock command — run it in your local shell (secrets never leave Bitwarden).', false);
          setTimeout(() => {
            copyBtn.textContent = 'Copy Unlock Cmd';
          }, 1600);
        } else {
          showApplyFeedback('Clipboard unavailable — select and copy the unlock command manually.', true);
        }
      });
      left.appendChild(copyBtn);
    }

    const recheckBtn = createEl('button', 'btn btn-sm btn-ghost', 'Check Vault');
    recheckBtn.type = 'button';
    recheckBtn.addEventListener('click', () => fetchApplyVaultStatus());
    left.appendChild(recheckBtn);

    bar.appendChild(left);

    const atsWrap = createEl('div', 'apply-ats-badges');
    atsWrap.appendChild(createEl('span', 'card-desc', 'Supported ATS:'));
    const supportedSet = new Set(
      Array.isArray(vs?.supported_ats)
        ? vs.supported_ats.map((x) => String(x || '').toLowerCase())
        : APPLY_SUPPORTED_ATS_LABELS.map((x) => x.key)
    );
    for (const item of APPLY_SUPPORTED_ATS_LABELS) {
      if (supportedSet.size && !supportedSet.has(item.key)) continue;
      atsWrap.appendChild(createEl('span', 'apply-ats-badge', item.label));
    }
    bar.appendChild(atsWrap);
  }

  function renderApplyCandidates() {
    const listEl = $('apply-queue-candidates');
    const countEl = $('apply-selected-count');
    const launchBtn = $('apply-launch-btn');
    if (!listEl) return;

    // Drop a review the moment the selection or mode it covered changes.
    if (state.applyReview && !applyReviewIsCurrent()) invalidateApplyReview();

    renderApplyProgress();
    const selectedCount = state.applySelectedIds.size;
    if (countEl) countEl.textContent = `${selectedCount} selected`;
    const reviewBtn = $('apply-review-btn');
    if (reviewBtn) reviewBtn.disabled = selectedCount === 0;
    if (launchBtn) launchBtn.disabled = !applyReviewIsCurrent();

    const { ready, blocked } = computeApplyQueue();

    listEl.replaceChildren();
    if (!ready.length) {
      listEl.appendChild(
        createEl('div', 'vault-item', 'No gate-passing queued roles match this ATS & search filter.')
      );
    }
    for (const c of ready) listEl.appendChild(buildApplyCandidateRow(state.applications[c.row], c));

    const blockedEl = $('apply-blocked-candidates');
    const blockedHead = $('apply-blocked-count');
    if (blockedHead) blockedHead.textContent = String(blocked.length);
    $('apply-blocked-section')?.classList.toggle('hidden', blocked.length === 0);
    if (blockedEl) {
      blockedEl.replaceChildren();
      for (const c of blocked) blockedEl.appendChild(buildApplyCandidateRow(state.applications[c.row], c));
    }

    renderApplyReviewPanel();
  }

  function renderApplyProgress() {
    const p = dailyGoalProgress();
    if ($('apply-progress-confirmed')) $('apply-progress-confirmed').textContent = String(p.confirmed);
    if ($('apply-progress-goal')) $('apply-progress-goal').textContent = `/ ${p.goal}`;
    if ($('apply-progress-remaining')) $('apply-progress-remaining').textContent = `${p.remaining} remaining`;
    if ($('apply-progress-date')) $('apply-progress-date').textContent = p.date || '—';
    const bar = $('apply-progress-bar');
    if (bar) bar.style.width = `${p.pct}%`;
    $('apply-progress-track')?.setAttribute('aria-valuenow', String(p.confirmed));
    $('apply-progress-track')?.setAttribute('aria-valuemax', String(p.goal));
  }

  function buildReqIdCopy(reqId) {
    const wrap = createEl('span', 'apply-req-id');
    if (!reqId) {
      wrap.appendChild(createEl('span', 'apply-req-missing', 'No requisition ID'));
      return wrap;
    }
    wrap.appendChild(createEl('code', 'apply-req-code', reqId));
    const btn = createEl('button', 'btn btn-sm btn-ghost apply-copy-btn', 'Copy');
    btn.type = 'button';
    btn.setAttribute('aria-label', `Copy requisition ID ${reqId}`);
    btn.addEventListener('click', async (e) => {
      e.preventDefault();
      e.stopPropagation();
      const ok = await copyPlainText(reqId);
      btn.textContent = ok ? 'Copied' : 'Copy failed';
      setTimeout(() => {
        btn.textContent = 'Copy';
      }, 1500);
    });
    wrap.appendChild(btn);
    return wrap;
  }

  const APPLY_READINESS_LABELS = {
    verified: 'Verified 1-page PDF',
    unchecked: 'PDF not verified',
    pending: 'Pre-flight pending',
  };

  /** `candidate` is a `ReadyCandidate` (has `readiness`) or a `BlockedCandidate` (has `reason`). */
  function buildApplyCandidateRow(app, candidate) {
    const blocked = !candidate.readiness;
    const checked = candidate.selected;
    const row = createEl(
      'div',
      `apply-candidate-row${checked ? ' is-checked' : ''}${blocked ? ' is-blocked' : ''}`
    );

    const left = createEl('div', 'apply-candidate-left');
    const cb = document.createElement('input');
    cb.type = 'checkbox';
    cb.checked = checked;
    cb.id = `apply-cb-${app.id}`;
    // Blocked roles can be deselected but never added.
    cb.disabled = blocked && !checked;
    cb.addEventListener('change', () => {
      if (cb.checked) state.applySelectedIds.add(app.id);
      else state.applySelectedIds.delete(app.id);
      renderApplyCandidates();
    });
    left.appendChild(cb);

    const info = document.createElement('div');
    const title = createEl('label', 'apply-candidate-title', `${app.company || 'Company'} — ${app.role || app.id}`);
    title.htmlFor = cb.id;
    info.appendChild(title);
    info.appendChild(buildReqIdCopy(app.reqId));
    const meta = createEl('div', 'role-meta');
    if (!blocked) {
      const label = APPLY_READINESS_LABELS[candidate.readiness];
      meta.appendChild(createEl('span', `chip apply-readiness-${candidate.readiness}`, label));
    }
    if (app.ats) meta.appendChild(createEl('span', 'chip', app.ats));
    if (app.location) meta.appendChild(createEl('span', 'chip', app.location));
    if (app.resume) meta.appendChild(createEl('span', 'chip', app.resume));
    info.appendChild(meta);
    if (blocked) {
      info.appendChild(createEl('div', 'apply-block-reason', candidate.reason));
      if (candidate.nextAction) {
        info.appendChild(createEl('div', 'apply-block-next', `Next: ${candidate.nextAction}`));
      }
    }
    left.appendChild(info);
    row.appendChild(left);

    const href = safeUrl(app.url);
    if (href) {
      const link = createEl('a', 'link-a', 'Open');
      link.href = href;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      row.appendChild(link);
    }
    return row;
  }

  function renderApplyReviewPanel() {
    const panel = $('apply-review-panel');
    if (!panel) return;
    const r = state.applyReview;
    panel.replaceChildren();
    panel.classList.toggle('hidden', !r);
    if (!r) return;
    const head = createEl('div', 'apply-review-head');
    head.appendChild(
      createEl(
        'strong',
        '',
        `Reviewed ${r.items.length} role(s) · ${APPLY_MODE_LABELS[r.mode] || r.mode} · campaign day ${r.today || '—'}`
      )
    );
    if (r.blockedCount > 0) {
      head.appendChild(createEl('span', 'pill apply-review-blocked', `${r.blockedCount} blocked`));
    }
    panel.appendChild(head);
    const list = createEl('ol', 'apply-review-list');
    for (const item of r.items) {
      const li = createEl('li', item.eligible ? 'apply-review-item' : 'apply-review-item is-blocked');
      li.appendChild(createEl('span', 'apply-review-name', `${item.company || ''} — ${item.role || ''}`));
      li.appendChild(buildReqIdCopy(item.req_id));
      if (!item.eligible) {
        li.appendChild(createEl('div', 'apply-block-reason', item.reason || 'Blocked'));
        if (item.next_action) li.appendChild(createEl('div', 'apply-block-next', `Next: ${item.next_action}`));
      }
      list.appendChild(li);
    }
    panel.appendChild(list);
  }

  function renderApplyRunsList(opts) {
    const listEl = $('apply-runs-list');
    if (!listEl) return;

    // Avoid destroying an actively focused verification code input during background 15s sync.
    if (opts && opts.preserveActiveInputs) {
      const active = document.activeElement;
      if (active && listEl.contains(active) && active.tagName === 'INPUT') {
        return;
      }
    }

    listEl.replaceChildren();
    const runs = (Array.isArray(state.applyRuns) ? state.applyRuns : [])
      .map(normalizeApplyRun)
      .filter(Boolean);

    if (!runs.length) {
      listEl.appendChild(
        createEl('div', 'vault-item', 'No apply batch runs yet. Select queued roles above and click "Create & Launch Apply Batch".')
      );
      return;
    }

    const appById = new Map(state.applications.filter((a) => a && a.id).map((a) => [a.id, a]));

    for (const run of runs) {
      const card = createEl('article', 'apply-run-card');

      const head = createEl('div', 'vault-item-head');
      const left = createEl('div', 'role-meta');
      left.appendChild(createEl('strong', 'tabular', run.id));
      left.appendChild(createEl('span', 'chip', APPLY_MODE_LABELS[run.mode] || run.mode));
      const runSt = String(run.status || 'created').toLowerCase();
      const runStCls = runSt === 'completed' ? 'apply-st-confirmed' : runSt === 'paused' ? 'apply-st-code_required' : runSt === 'cancelled' ? 'apply-st-cancelled' : 'apply-st-running';
      left.appendChild(createEl('span', `policy-badge ${runStCls}`, runSt.toUpperCase()));
      if (run.updated_at || run.created_at) {
        left.appendChild(createEl('span', 'card-desc tabular', formatLocalTimestamp(run.updated_at || run.created_at)));
      }
      head.appendChild(left);

      const actions = createEl('div', 'inline-actions');
      if (runSt !== 'completed' && runSt !== 'cancelled') {
        const startBtn = createEl('button', 'btn btn-primary btn-sm', 'Start / Resume');
        startBtn.type = 'button';
        startBtn.addEventListener('click', () => startOrResumeApplyRun(run.id, startBtn));
        actions.appendChild(startBtn);

        const cancelBtn = createEl('button', 'btn btn-sm btn-danger-ghost', 'Cancel');
        cancelBtn.type = 'button';
        bindTwoClickDelete(cancelBtn, () => cancelApplyRun(run.id, cancelBtn), 'Cancel');
        actions.appendChild(cancelBtn);
      }
      head.appendChild(actions);
      card.appendChild(head);

      const summaryStrip = createEl('div', 'role-meta');
      summaryStrip.appendChild(createEl('span', 'pill pill-vault-unlocked tabular', `Confirmed: ${run.confirmed_count}`));
      summaryStrip.appendChild(createEl('span', 'pill swarm-pill-warn tabular', `Paused: ${run.paused_count}`));
      summaryStrip.appendChild(createEl('span', 'pill tabular', `Failed / Blocked: ${run.failed_count}`));
      summaryStrip.appendChild(createEl('span', 'pill tabular', `Total: ${run.total_items}`));
      card.appendChild(summaryStrip);

      const itemsWrap = createEl('div', 'apply-items-list');
      for (const item of run.items) {
        if (!item || typeof item !== 'object') continue;
        const stKey = String(item.status || 'pending').toLowerCase();
        const stMeta = APPLY_ITEM_STATUS_META[stKey] || { label: stKey, cls: 'apply-st-pending' };
        const matchedApp = appById.get(item.opportunity_id) || {};
        const itemTitle = matchedApp.company
          ? `${matchedApp.company} — ${matchedApp.role || item.opportunity_id}`
          : item.opportunity_id || item.id;

        const row = createEl('div', 'apply-item-row');
        const rowHead = createEl('div', 'vault-item-head');
        rowHead.appendChild(createEl('span', '', itemTitle));

        const rowRight = createEl('div', 'role-meta');
        if (item.ats) rowRight.appendChild(createEl('span', 'chip', item.ats));
        if (item.resume_path) {
          const shortResume = String(item.resume_path).split('/').pop() || item.resume_path;
          rowRight.appendChild(createEl('span', 'chip', shortResume));
        }
        rowRight.appendChild(createEl('span', `policy-badge ${stMeta.cls}`, stMeta.label));
        rowHead.appendChild(rowRight);
        row.appendChild(rowHead);

        if (item.last_message) {
          row.appendChild(createEl('div', 'card-desc', item.last_message));
        }

        // Actionable resolution controls by item status
        if (stKey === 'code_required') {
          const codeRow = createEl('div', 'apply-code-row');
          const codeInput = createEl('input', 'search-input apply-code-input');
          codeInput.type = 'text';
          codeInput.maxLength = 12;
          codeInput.placeholder = '8-char code';
          codeInput.value = state.applyCodeDrafts.get(item.id) || '';
          codeInput.setAttribute('aria-label', `Verification code for ${itemTitle}`);
          codeInput.addEventListener('input', () => {
            state.applyCodeDrafts.set(item.id, codeInput.value);
          });

          const codeBtn = createEl('button', 'btn btn-primary btn-sm', 'Submit Code & Resume');
          codeBtn.type = 'button';
          codeBtn.addEventListener('click', () => {
            provideApplyVerificationCode(run.id, item.id, codeInput.value, codeBtn);
          });
          codeInput.addEventListener('keydown', (e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              provideApplyVerificationCode(run.id, item.id, codeInput.value, codeBtn);
            }
          });
          codeRow.appendChild(codeInput);
          codeRow.appendChild(codeBtn);
          row.appendChild(codeRow);
        } else if (stKey === 'needs_input') {
          const missing = parseMissingQuestions(item);
          const missingList = createEl('div', 'apply-missing-list');
          const questionsToShow = missing.length ? missing : [item.last_message || 'Unverified ATS custom question'];
          for (const qText of questionsToShow) {
            const qRow = createEl('div', 'apply-missing-item');
            qRow.appendChild(createEl('span', '', qText));
            const addVaultBtn = createEl('button', 'btn btn-primary btn-sm', 'Add to Answer Vault');
            addVaultBtn.type = 'button';
            addVaultBtn.addEventListener('click', () => jumpAddMissingQuestionToAnswerVault(qText));
            qRow.appendChild(addVaultBtn);
            missingList.appendChild(qRow);
          }
          row.appendChild(missingList);
        } else if (stKey === 'bot_check') {
          const botRow = createEl('div', 'inline-actions');
          botRow.appendChild(createEl('span', 'safety-pill-amber', 'Human verification required — never bypassed'));
          const manualHref = safeUrl(item.apply_url || matchedApp.url);
          if (manualHref) {
            const link = createEl('a', 'btn btn-sm', 'Open Form Manually ↗');
            link.href = manualHref;
            link.target = '_blank';
            link.rel = 'noopener noreferrer';
            botRow.appendChild(link);
          }
          row.appendChild(botRow);
        } else if (stKey === 'confirmed') {
          const confHref = safeUrl(item.confirmation_url || item.apply_url || matchedApp.url);
          if (confHref) {
            const link = createEl('a', 'link-a', 'Open Confirmation / Posting ↗');
            link.href = confHref;
            link.target = '_blank';
            link.rel = 'noopener noreferrer';
            row.appendChild(link);
          }
        }

        itemsWrap.appendChild(row);
      }

      card.appendChild(itemsWrap);
      listEl.appendChild(card);
    }
  }

  function renderApplyView(opts) {
    const isLive = state.mode === 'local_live';
    const staticNotice = $('apply-static-notice');
    const liveWrap = $('apply-live-wrap');
    const profBtn = $('apply-profile-toggle');
    const refBtn = $('apply-refresh-btn');
    const countPill = $('apply-count-pill');

    if (staticNotice) staticNotice.classList.toggle('hidden', isLive);
    if (liveWrap) liveWrap.classList.toggle('hidden', !isLive);
    if (profBtn) profBtn.classList.toggle('hidden', !isLive);
    if (refBtn) refBtn.classList.toggle('hidden', !isLive);

    const queuedCount = computeApplyQueue().matching;
    if (countPill) {
      countPill.textContent = String(queuedCount);
      countPill.classList.toggle('hidden', !isLive || queuedCount === 0);
    }

    if (!isLive) return;

    renderApplyCapabilitiesStrip();
    renderApplyVaultBar();
    renderApplyCandidates();
    renderApplyRunsList(opts);
  }

  // --- Active Deadlines & Assessments + Dabney.moe B2B CRM -----------------
  const ASSESSMENT_KIND_LABELS = {
    ai_interview: 'AI Interview',
    coding_oa: 'Coding OA',
    recruiter_screen: 'Recruiter Screen',
    technical_loop: 'Technical Loop',
    take_home: 'Take-Home',
    b2b_discovery: 'B2B Discovery',
  };

  const B2B_VERTICAL_LABELS = {
    legal_ai: 'Legal AI',
    boutique_law: 'Boutique Law',
    gpu_compute: 'GPU / Compute',
    healthcare_compliance: 'Healthcare Compliance',
    rust_systems: 'Rust Systems',
    other: 'Other',
  };

  const B2B_STAGE_LABELS = {
    prospect: 'Prospect',
    pitched: 'Pitched',
    discovery: 'Discovery',
    proposal: 'Proposal',
    active_retainer: 'Active Retainer',
    won: 'Won',
    passed: 'Passed',
  };

  function showDeadlinesFeedback(message, isError) {
    const el = $('deadlines-feedback');
    if (!el) return;
    el.textContent = String(message || '');
    el.classList.toggle('is-error', Boolean(isError));
    el.classList.remove('hidden');
  }

  function showB2bFeedback(message, isError) {
    const el = $('b2b-feedback');
    if (!el) return;
    el.textContent = String(message || '');
    el.classList.toggle('is-error', Boolean(isError));
    el.classList.remove('hidden');
  }

  function formatRelativeCountdown(dueAt, status) {
    const st = String(status || 'upcoming').toLowerCase();
    if (st === 'completed') return { label: 'Completed', urgency: 'done' };
    if (st === 'skipped') return { label: 'Skipped', urgency: 'done' };

    const ts = Date.parse(String(dueAt || ''));
    if (!Number.isFinite(ts)) {
      return { label: String(dueAt || 'Scheduled'), urgency: 'upcoming' };
    }

    const diffMs = ts - Date.now();
    const absHours = Math.floor(Math.abs(diffMs) / 3600000);
    const absMins = Math.floor((Math.abs(diffMs) % 3600000) / 60000);
    if (diffMs <= 0) {
      const overdueStr = absHours >= 24
        ? `${Math.floor(absHours / 24)}d ${absHours % 24}h`
        : absHours > 0
          ? `${absHours}h ${absMins}m`
          : `${Math.max(1, absMins)}m`;
      return { label: `Overdue ${overdueStr}`, urgency: 'urgent' };
    }
    if (absHours < 48) {
      const rem = absHours > 0 ? `${absHours}h ${absMins}m` : `${Math.max(1, absMins)}m`;
      return { label: `Due in ${rem} · URGENT`, urgency: 'urgent' };
    }
    const days = Math.floor(absHours / 24);
    const remHours = absHours % 24;
    return { label: `Due in ${days}d ${remHours}h`, urgency: 'upcoming' };
  }

  async function fetchAssessments() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/assessments', { cache: 'no-cache' });
      if (!resp.ok) return;
      const body = await resp.json();
      state.assessments = Array.isArray(body.assessments) ? body.assessments : [];
      state.assessmentsSummary = body.summary || null;
      renderDeadlinesSection();
    } catch (_) {}
  }

  async function createAssessment() {
    if (state.mode !== 'local_live') return;
    const companyEl = $('assessment-new-company');
    const titleEl = $('assessment-new-title');
    const kindEl = $('assessment-new-kind');
    const dueEl = $('assessment-new-due');
    const durEl = $('assessment-new-duration');
    const statusEl = $('assessment-new-status');
    const urlEl = $('assessment-new-url');
    const notesEl = $('assessment-new-notes');
    const submitBtn = $('assessment-new-submit');

    const company = companyEl ? companyEl.value.trim() : '';
    const title = titleEl ? titleEl.value.trim() : '';
    const kind = kindEl ? kindEl.value.trim() : 'ai_interview';
    const rawDue = dueEl ? dueEl.value.trim() : '';
    const durationMinutes = Math.max(5, Math.min(1440, Number(durEl?.value || 60) || 60));
    const status = statusEl ? statusEl.value.trim() : 'upcoming';
    const rawUrl = urlEl ? urlEl.value.trim() : '';
    const prepNotes = notesEl ? notesEl.value.trim() : '';

    if (!company) {
      showDeadlinesFeedback('Company name is required.', true);
      companyEl?.focus();
      return;
    }
    if (!title) {
      showDeadlinesFeedback('Assessment or interview title is required.', true);
      titleEl?.focus();
      return;
    }
    if (!rawDue) {
      showDeadlinesFeedback('Due date and time are required.', true);
      dueEl?.focus();
      return;
    }
    if (rawUrl && !safeUrl(rawUrl)) {
      showDeadlinesFeedback('URL must start with http:// or https://.', true);
      urlEl?.focus();
      return;
    }

    const parsedDue = new Date(rawDue);
    const dueIso = Number.isFinite(parsedDue.getTime()) ? parsedDue.toISOString() : rawDue;

    if (submitBtn) {
      submitBtn.disabled = true;
      submitBtn.textContent = 'Saving…';
    }

    try {
      const resp = await fetch('/api/assessments', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          company,
          title,
          kind,
          due_at: dueIso,
          duration_minutes: durationMinutes,
          status,
          url: rawUrl,
          prep_notes: prepNotes,
        }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      $('assessment-create-form')?.reset();
      state.assessmentCreateOpen = false;
      $('assessment-create-form')?.classList.add('hidden');
      showDeadlinesFeedback(`Added deadline: ${company} — ${title}.`, false);
      await fetchAssessments();
    } catch (err) {
      showDeadlinesFeedback(`Failed to add deadline: ${err.message || err}`, true);
    } finally {
      if (submitBtn) {
        submitBtn.disabled = false;
        submitBtn.textContent = 'Save Deadline';
      }
    }
  }

  async function markAssessmentCompleted(id, btn) {
    if (state.mode !== 'local_live' || !id) return;
    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Updating…';
    }
    try {
      const resp = await fetch(`/api/assessments/${encodeURIComponent(id)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ status: 'completed' }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      showDeadlinesFeedback(`Marked "${body.assessment?.title || id}" as completed.`, false);
      await fetchAssessments();
    } catch (err) {
      showDeadlinesFeedback(`Failed to update deadline: ${err.message || err}`, true);
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Mark Completed';
      }
    }
  }

  async function deleteAssessment(id, btn) {
    if (state.mode !== 'local_live' || !id) return;
    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Deleting…';
    }
    try {
      const resp = await fetch(`/api/assessments/${encodeURIComponent(id)}`, {
        method: 'DELETE',
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      showDeadlinesFeedback(`Deleted deadline "${id}".`, false);
      await fetchAssessments();
    } catch (err) {
      showDeadlinesFeedback(`Delete failed: ${err.message || err}`, true);
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Delete';
      }
    }
  }

  async function saveAssessmentEdit(id, patch, saveBtn) {
    if (state.mode !== 'local_live' || !id) return;
    if (patch.url && !safeUrl(patch.url)) {
      showDeadlinesFeedback('URL must start with http:// or https://.', true);
      return;
    }
    if (saveBtn) {
      saveBtn.disabled = true;
      saveBtn.textContent = 'Saving…';
    }
    try {
      const resp = await fetch(`/api/assessments/${encodeURIComponent(id)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(patch),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      state.editingAssessmentId = '';
      showDeadlinesFeedback(`Updated deadline "${body.assessment?.title || id}".`, false);
      await fetchAssessments();
    } catch (err) {
      showDeadlinesFeedback(`Update failed: ${err.message || err}`, true);
      if (saveBtn) {
        saveBtn.disabled = false;
        saveBtn.textContent = 'Save';
      }
    }
  }

  function jumpToPrepForCompany(company) {
    const norm = String(company || '').trim().toLowerCase();
    if (norm) {
      const match = state.applications.find(
        (a) => a && a.id && String(a.company || '').toLowerCase().includes(norm)
      );
      if (match) {
        state.selectedPrepOpportunityId = match.id;
      }
    }
    switchTab('prep');
    renderPrepView();
  }

  function renderDeadlinesSection(opts) {
    const isLive = state.mode === 'local_live';
    const addBtn = $('assessment-add-toggle');
    const hideBtn = $('deadlines-hide-completed-toggle');
    const staticNote = $('deadlines-static-note');
    const statUp = $('deadlines-stat-upcoming');
    const statDone = $('deadlines-stat-completed');
    const listEl = $('deadlines-list');

    if (addBtn) addBtn.classList.toggle('hidden', !isLive);
    if (staticNote) staticNote.classList.toggle('hidden', isLive);
    if (!isLive) {
      $('assessment-create-form')?.classList.add('hidden');
      if (hideBtn) hideBtn.classList.add('hidden');
    }

    const items = Array.isArray(state.assessments) ? state.assessments : [];
    const summary = state.assessmentsSummary || {
      upcoming: items.filter((a) => ['upcoming', 'in_progress'].includes(String(a?.status || '').toLowerCase())).length,
      completed: items.filter((a) => String(a?.status || '').toLowerCase() === 'completed').length,
    };

    const doneCount = (summary.completed ?? 0) + (summary.skipped ?? 0);
    if (statUp) statUp.textContent = `Upcoming: ${isLive ? ((summary.upcoming ?? 0) + (summary.in_progress ?? 0)) : 0}`;
    if (statDone) statDone.textContent = `Completed: ${isLive ? (summary.completed ?? 0) : 0}`;
    if (hideBtn && isLive) {
      hideBtn.classList.toggle('hidden', doneCount === 0);
      hideBtn.textContent = state.hideCompletedDeadlines ? 'Show Completed' : 'Hide Completed';
      hideBtn.setAttribute('aria-pressed', state.hideCompletedDeadlines ? 'true' : 'false');
    }

    if (!listEl || !isLive) {
      if (listEl) listEl.replaceChildren();
      return;
    }

    if (opts && opts.preserveInlineEditor && state.editingAssessmentId) {
      return;
    }

    listEl.replaceChildren();

    const visibleItems = state.hideCompletedDeadlines
      ? items.filter((a) => !['completed', 'skipped'].includes(String(a?.status || '').toLowerCase()))
      : items;

    if (!visibleItems.length) {
      listEl.appendChild(
        createEl(
          'div',
          'vault-item',
          items.length
            ? 'All tracked deadlines are completed. Click "Show Completed" to inspect past deadlines.'
            : 'No active assessments or interview deadlines yet. Click "+ Add Deadline" to track one.'
        )
      );
      return;
    }

    for (const a of visibleItems) {
      if (!a || typeof a !== 'object') continue;
      const st = String(a.status || 'upcoming').toLowerCase();
      const cd = formatRelativeCountdown(a.due_at, st);
      const isEditing = Boolean(a.id) && a.id === state.editingAssessmentId;
      const cardCls = cd.urgency === 'urgent' ? 'is-urgent' : cd.urgency === 'done' ? 'is-done' : 'is-upcoming';
      const badgeCls = cd.urgency === 'urgent' ? 'countdown-urgent' : cd.urgency === 'done' ? 'countdown-done' : 'countdown-ok';

      const card = createEl('article', `deadline-card ${cardCls}`);
      card.setAttribute('tabindex', '0');
      const top = createEl('div', 'deadline-card-body');

      const head = createEl('div', 'vault-item-head deadline-card-head');
      head.appendChild(createEl('span', 'deadline-card-title', `${a.company || 'Company'} — ${a.title || ''}`));
      head.appendChild(createEl('span', `policy-badge ${badgeCls}`, cd.label));
      top.appendChild(head);

      if (isEditing) {
        const editor = createEl('div', 'answer-inline-editor');
        editor.addEventListener('keydown', (e) => {
          if (e.key === 'Escape') {
            state.editingAssessmentId = '';
            renderDeadlinesSection();
          }
        });

        const grid = createEl('div', 'answer-inline-grid');

        const dueWrap = createEl('div', 'discover-field');
        dueWrap.appendChild(createEl('label', 'field-label', 'Due At (Local Time)'));
        const dueInput = createEl('input', 'search-input discover-input');
        dueInput.type = 'datetime-local';
        dueInput.value = isoToLocalDatetimeInput(a.due_at);
        dueWrap.appendChild(dueInput);
        grid.appendChild(dueWrap);

        const stWrap = createEl('div', 'discover-field');
        stWrap.appendChild(createEl('label', 'field-label', 'Status'));
        const stSel = createEl('select', 'discover-select');
        for (const [k, lbl] of [['upcoming', 'Upcoming'], ['in_progress', 'In Progress'], ['completed', 'Completed'], ['skipped', 'Skipped']]) {
          const opt = createEl('option', '', lbl);
          opt.value = k;
          stSel.appendChild(opt);
        }
        stSel.value = st;
        stWrap.appendChild(stSel);
        grid.appendChild(stWrap);

        const durWrap = createEl('div', 'discover-field');
        durWrap.appendChild(createEl('label', 'field-label', 'Duration (min)'));
        const durInput = createEl('input', 'search-input discover-input');
        durInput.type = 'number';
        durInput.min = '5';
        durInput.max = '1440';
        durInput.value = String(a.duration_minutes || 60);
        durWrap.appendChild(durInput);
        grid.appendChild(durWrap);

        const urlWrap = createEl('div', 'discover-field');
        urlWrap.appendChild(createEl('label', 'field-label', 'Portal URL'));
        const urlInput = createEl('input', 'search-input discover-input');
        urlInput.type = 'url';
        urlInput.value = a.url || '';
        urlInput.placeholder = 'https://...';
        urlWrap.appendChild(urlInput);
        grid.appendChild(urlWrap);
        editor.appendChild(grid);

        editor.appendChild(createEl('label', 'field-label', 'Prep Notes (Local-Only)'));
        const notesArea = createEl('textarea', 'draft-textarea app-edit-textarea');
        notesArea.rows = 2;
        notesArea.value = a.prep_notes || '';
        editor.appendChild(notesArea);

        const editBtns = createEl('div', 'inline-actions');
        const cancelBtn = createEl('button', 'btn btn-sm', 'Cancel');
        cancelBtn.type = 'button';
        cancelBtn.addEventListener('click', () => {
          state.editingAssessmentId = '';
          renderDeadlinesSection();
        });
        const saveBtn = createEl('button', 'btn btn-primary btn-sm', 'Save');
        saveBtn.type = 'button';
        saveBtn.addEventListener('click', () => {
          const parsedDue = dueInput.value ? new Date(dueInput.value) : null;
          const dueIso = parsedDue && Number.isFinite(parsedDue.getTime()) ? parsedDue.toISOString() : a.due_at;
          saveAssessmentEdit(
            a.id,
            {
              due_at: dueIso,
              status: stSel.value,
              duration_minutes: Math.max(5, Math.min(1440, Number(durInput.value || 60) || 60)),
              url: urlInput.value.trim(),
              prep_notes: notesArea.value.trim(),
            },
            saveBtn
          );
        });
        editBtns.appendChild(cancelBtn);
        editBtns.appendChild(saveBtn);
        editor.appendChild(editBtns);
        top.appendChild(editor);
      } else {
        const meta = createEl('div', 'role-meta');
        const kindLabel = ASSESSMENT_KIND_LABELS[a.kind] || a.kind || 'Assessment';
        meta.appendChild(createEl('span', 'chip', kindLabel));
        if (Number(a.duration_minutes || 0) > 0) {
          meta.appendChild(createEl('span', 'chip tabular', `${a.duration_minutes}m`));
        }
        if (a.due_at) {
          meta.appendChild(createEl('span', 'chip tabular', formatLocalTimestamp(a.due_at)));
        }
        const href = safeUrl(a.url);
        if (href) {
          const link = createEl('a', 'link-a', 'Open Portal');
          link.href = href;
          link.target = '_blank';
          link.rel = 'noopener noreferrer';
          meta.appendChild(link);
        }
        top.appendChild(meta);

        if (a.prep_notes && String(a.prep_notes).trim()) {
          top.appendChild(createEl('div', 'vault-msg', a.prep_notes));
        }
      }
      card.appendChild(top);

      if (!isEditing) {
        const footer = createEl('div', 'deadline-card-footer');
        const primaryRow = createEl('div', 'deadline-primary-actions');
        const prepBtn = createEl('button', 'btn btn-sm deadline-primary-btn', 'Prep Pack');
        prepBtn.type = 'button';
        prepBtn.addEventListener('click', () => jumpToPrepForCompany(a.company));
        primaryRow.appendChild(prepBtn);

        const practiceBtn = createEl('button', 'btn btn-sm deadline-primary-btn', 'Practice Lab');
        practiceBtn.type = 'button';
        practiceBtn.addEventListener('click', () => switchTab('practice'));
        primaryRow.appendChild(practiceBtn);
        footer.appendChild(primaryRow);

        const utilityRow = createEl('div', 'deadline-utility-actions');
        const editBtn = createEl('button', 'btn btn-ghost btn-xs deadline-util-btn', 'Edit');
        editBtn.type = 'button';
        editBtn.title = 'Edit deadline details';
        editBtn.addEventListener('click', () => {
          state.editingAssessmentId = a.id;
          renderDeadlinesSection();
        });
        utilityRow.appendChild(editBtn);

        if (st !== 'completed') {
          const doneBtn = createEl('button', 'btn btn-ghost btn-xs deadline-util-btn deadline-done-btn', '✓ Done');
          doneBtn.type = 'button';
          doneBtn.title = 'Mark Completed';
          doneBtn.setAttribute('aria-label', 'Mark deadline completed');
          doneBtn.addEventListener('click', () => markAssessmentCompleted(a.id, doneBtn));
          utilityRow.appendChild(doneBtn);
        }
        const delBtn = createEl('button', 'btn btn-ghost btn-xs btn-danger-ghost deadline-util-btn', 'Delete');
        delBtn.type = 'button';
        delBtn.title = 'Delete deadline (click twice to confirm)';
        bindTwoClickDelete(delBtn, () => deleteAssessment(a.id, delBtn));
        utilityRow.appendChild(delBtn);
        footer.appendChild(utilityRow);
        card.appendChild(footer);
      }

      listEl.appendChild(card);
    }
  }

  async function fetchB2bLeads() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/b2b-leads', { cache: 'no-cache' });
      if (!resp.ok) return;
      const body = await resp.json();
      state.b2bLeads = Array.isArray(body.leads) ? body.leads : [];
      state.b2bSummary = body.summary || null;
      renderB2bCrmSection();
    } catch (_) {}
  }

  async function createB2bLead() {
    if (state.mode !== 'local_live') return;
    const orgEl = $('b2b-new-org');
    const vertEl = $('b2b-new-vertical');
    const stageEl = $('b2b-new-stage');
    const locEl = $('b2b-new-location');
    const rateEl = $('b2b-new-rate');
    const contactEl = $('b2b-new-contact');
    const channelEl = $('b2b-new-channel');
    const pitchEl = $('b2b-new-pitch');
    const submitBtn = $('b2b-new-submit');

    const organization = orgEl ? orgEl.value.trim() : '';
    if (!organization) {
      showB2bFeedback('Organization name is required.', true);
      orgEl?.focus();
      return;
    }

    if (submitBtn) {
      submitBtn.disabled = true;
      submitBtn.textContent = 'Saving…';
    }

    try {
      const resp = await fetch('/api/b2b-leads', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          organization,
          vertical: vertEl ? vertEl.value : 'rust_systems',
          stage: stageEl ? stageEl.value : 'prospect',
          location: locEl ? locEl.value.trim() : '',
          rate_or_retainer: rateEl ? rateEl.value.trim() : '',
          contact_name: contactEl ? contactEl.value.trim() : '',
          contact_channel: channelEl ? channelEl.value.trim() : '',
          pitch_angle: pitchEl ? pitchEl.value.trim() : '',
        }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      $('b2b-create-form')?.reset();
      state.b2bCreateOpen = false;
      $('b2b-create-form')?.classList.add('hidden');
      saveUiState();
      showB2bFeedback(`Saved B2B lead "${body.lead?.organization || organization}".`, false);
      await fetchB2bLeads();
    } catch (err) {
      showB2bFeedback(`Failed to save B2B lead: ${err.message || err}`, true);
    } finally {
      if (submitBtn) {
        submitBtn.disabled = false;
        submitBtn.textContent = 'Save B2B Lead';
      }
    }
  }

  async function updateB2bLeadStage(id, stage) {
    if (state.mode !== 'local_live' || !id) return;
    try {
      const resp = await fetch(`/api/b2b-leads/${encodeURIComponent(id)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ stage }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      showB2bFeedback(
        `Updated "${body.lead?.organization || id}" stage to ${B2B_STAGE_LABELS[stage] || stage}.`,
        false
      );
      await fetchB2bLeads();
    } catch (err) {
      showB2bFeedback(`Stage update failed: ${err.message || err}`, true);
    }
  }

  async function draftB2bPitch(lead, btn) {
    if (state.mode !== 'local_live' || !lead || !lead.id) return;
    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Drafting…';
    }
    try {
      const resp = await fetch(`/api/b2b-leads/${encodeURIComponent(lead.id)}/draft-pitch`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({}),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      state.b2bDraftsByLeadId.set(lead.id, {
        subject: body.subject || '',
        body: body.body || '',
        requires_human_send: body.requires_human_send !== false,
      });
      showB2bFeedback(
        `Generated human-gated B2B pitch draft for "${lead.organization}" (review & send manually — never auto-sent).`,
        false
      );
      await fetchB2bLeads();
    } catch (err) {
      showB2bFeedback(`Pitch draft failed: ${err.message || err}`, true);
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Draft B2B Pitch';
      }
    }
  }

  async function copyB2bDraft(subject, bodyText, btn) {
    const text = subject ? `Subject: ${subject}\n\n${bodyText}` : String(bodyText || '');
    if (!text.trim()) return;
    let copied = false;
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        await navigator.clipboard.writeText(text);
        copied = true;
      }
    } catch (_) {
      copied = false;
    }
    if (!copied) {
      try {
        const ta = document.createElement('textarea');
        ta.value = text;
        ta.setAttribute('readonly', '');
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        copied = document.execCommand('copy');
        ta.remove();
      } catch (_) {
        copied = false;
      }
    }
    if (copied) {
      showB2bFeedback('Copied B2B pitch draft to clipboard (human-gated — review before sending).', false);
      if (btn) {
        btn.textContent = 'Copied ✓';
        setTimeout(() => {
          if (btn) btn.textContent = 'Copy Draft';
        }, 2000);
      }
    } else {
      showB2bFeedback('Clipboard write was blocked by browser permissions.', true);
    }
  }

  async function deleteB2bLead(id, btn) {
    if (state.mode !== 'local_live' || !id) return;
    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Deleting…';
    }
    try {
      const resp = await fetch(`/api/b2b-leads/${encodeURIComponent(id)}`, {
        method: 'DELETE',
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      state.b2bDraftsByLeadId.delete(id);
      showB2bFeedback(`Deleted B2B lead "${id}".`, false);
      await fetchB2bLeads();
    } catch (err) {
      showB2bFeedback(`Delete failed: ${err.message || err}`, true);
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Delete';
      }
    }
  }

  function filteredB2bLeads() {
    const f = state.b2bFilters;
    const q = String(f.search || '').trim().toLowerCase();
    return state.b2bLeads.filter((l) => {
      if (!l || typeof l !== 'object') return false;
      if (f.vertical && f.vertical !== 'all' && String(l.vertical || '').toLowerCase() !== f.vertical) {
        return false;
      }
      if (f.stage && f.stage !== 'all' && String(l.stage || '').toLowerCase() !== f.stage) {
        return false;
      }
      if (q) {
        const blob = [l.organization, l.vertical, l.location, l.contact_name, l.contact_channel, l.rate_or_retainer, l.pitch_angle].join(' ').toLowerCase();
        if (!blob.includes(q)) return false;
      }
      return true;
    });
  }

  async function saveB2bLeadEdit(id, patch, saveBtn) {
    if (state.mode !== 'local_live' || !id) return;
    if (saveBtn) {
      saveBtn.disabled = true;
      saveBtn.textContent = 'Saving…';
    }
    try {
      const resp = await fetch(`/api/b2b-leads/${encodeURIComponent(id)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(patch),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      if (state.editingB2bLeadId === id) state.editingB2bLeadId = '';
      if (Object.prototype.hasOwnProperty.call(patch, 'last_draft')) {
        state.b2bDraftDirtyIds.delete(id);
        state.b2bDraftsByLeadId.set(id, parseStoredDraft(patch.last_draft));
      }
      showB2bFeedback(`Saved updates for "${body.lead?.organization || id}".`, false);
      await fetchB2bLeads();
    } catch (err) {
      showB2bFeedback(`Save failed: ${err.message || err}`, true);
      if (saveBtn) {
        saveBtn.disabled = false;
        saveBtn.textContent = 'Save';
      }
    }
  }

  function renderB2bCrmSection(opts) {
    const isLive = state.mode === 'local_live';
    const staticNotice = $('b2b-static-notice');
    const liveWrap = $('b2b-live-wrap');
    const statTotal = $('b2b-stat-total');
    const statPipe = $('b2b-stat-pipeline');
    const statRet = $('b2b-stat-retainers');
    const listEl = $('b2b-leads-list');

    if (staticNotice) staticNotice.classList.toggle('hidden', isLive);
    if (liveWrap) liveWrap.classList.toggle('hidden', !isLive);

    const all = Array.isArray(state.b2bLeads) ? state.b2bLeads : [];
    const summary = state.b2bSummary || {
      total: all.length,
      active_pipeline: all.filter((l) => ['prospect', 'pitched', 'discovery', 'proposal'].includes(String(l?.stage || '').toLowerCase())).length,
      active_retainer: all.filter((l) => String(l?.stage || '').toLowerCase() === 'active_retainer').length,
      won: all.filter((l) => String(l?.stage || '').toLowerCase() === 'won').length,
    };

    if (statTotal) statTotal.textContent = `Total Leads: ${isLive ? (summary.total ?? all.length) : 0}`;
    if (statPipe) statPipe.textContent = `Active Pipeline: ${isLive ? (summary.active_pipeline ?? 0) : 0}`;
    if (statRet) statRet.textContent = `Retainers / Won: ${isLive ? ((summary.active_retainer ?? 0) + (summary.won ?? 0)) : 0}`;

    if (!isLive || !listEl) return;
    if (opts && opts.preserveInlineEditor && (state.editingB2bLeadId || state.b2bDraftDirtyIds.size > 0)) {
      return;
    }

    listEl.replaceChildren();

    const rows = filteredB2bLeads();
    if (!rows.length) {
      listEl.appendChild(
        createEl('div', 'vault-item', 'No B2B leads match this filter. Click "+ Add B2B Lead" to track a consulting prospect.')
      );
      return;
    }

    for (const lead of rows) {
      const isEditing = Boolean(lead.id) && lead.id === state.editingB2bLeadId;
      const card = createEl('article', 'answer-card');
      const top = document.createElement('div');

      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', '', lead.organization || lead.id));
      const badges = createEl('div', 'role-meta');
      badges.appendChild(
        createEl('span', 'b2b-vertical-badge', B2B_VERTICAL_LABELS[lead.vertical] || lead.vertical || 'Other')
      );
      if (lead.rate_or_retainer) {
        badges.appendChild(createEl('span', 'b2b-rate-pill', lead.rate_or_retainer));
      }
      head.appendChild(badges);
      top.appendChild(head);

      if (isEditing) {
        const editor = createEl('div', 'answer-inline-editor');
        editor.addEventListener('keydown', (e) => {
          if (e.key === 'Escape') {
            state.editingB2bLeadId = '';
            renderB2bCrmSection();
          }
        });
        const grid = createEl('div', 'answer-inline-grid');

        const mkField = (lbl, val, placeholder) => {
          const w = createEl('div', 'discover-field');
          w.appendChild(createEl('label', 'field-label', lbl));
          const inp = createEl('input', 'search-input discover-input');
          inp.type = 'text';
          inp.value = val || '';
          inp.placeholder = placeholder || '';
          w.appendChild(inp);
          return { w, inp };
        };

        const fLoc = mkField('Location', lead.location, 'Phoenix, AZ / Remote');
        const fRate = mkField('Rate / Retainer', lead.rate_or_retainer, '$150/hr or $10k/mo');
        const fContact = mkField('Contact Name', lead.contact_name, 'Director of Engineering');
        const fChan = mkField('Contact Channel / URL', lead.contact_channel, 'https://... or referral note');
        grid.appendChild(fLoc.w);
        grid.appendChild(fRate.w);
        grid.appendChild(fContact.w);
        grid.appendChild(fChan.w);
        editor.appendChild(grid);

        editor.appendChild(createEl('label', 'field-label', 'Pitch Angle'));
        const pitchArea = createEl('textarea', 'draft-textarea app-edit-textarea');
        pitchArea.rows = 2;
        pitchArea.value = lead.pitch_angle || '';
        editor.appendChild(pitchArea);

        const editActions = createEl('div', 'inline-actions');
        const cancelBtn = createEl('button', 'btn btn-sm', 'Cancel');
        cancelBtn.type = 'button';
        cancelBtn.addEventListener('click', () => {
          state.editingB2bLeadId = '';
          renderB2bCrmSection();
        });
        const saveBtn = createEl('button', 'btn btn-primary btn-sm', 'Save');
        saveBtn.type = 'button';
        saveBtn.addEventListener('click', () => {
          saveB2bLeadEdit(
            lead.id,
            {
              location: fLoc.inp.value.trim(),
              rate_or_retainer: fRate.inp.value.trim(),
              contact_name: fContact.inp.value.trim(),
              contact_channel: fChan.inp.value.trim(),
              pitch_angle: pitchArea.value.trim(),
            },
            saveBtn
          );
        });
        editActions.appendChild(cancelBtn);
        editActions.appendChild(saveBtn);
        editor.appendChild(editActions);
        top.appendChild(editor);
      } else {
        const meta = createEl('div', 'role-meta');
        if (lead.location) meta.appendChild(createEl('span', 'chip', lead.location));
        if (lead.contact_name) meta.appendChild(createEl('span', 'chip', lead.contact_name));
        if (lead.contact_channel) {
          const href = safeUrl(lead.contact_channel);
          if (href) {
            const link = createEl('a', 'link-a', 'Contact Link');
            link.href = href;
            link.target = '_blank';
            link.rel = 'noopener noreferrer';
            meta.appendChild(link);
          } else {
            meta.appendChild(createEl('span', 'chip', lead.contact_channel));
          }
        }
        if (meta.childNodes.length) top.appendChild(meta);

        if (lead.pitch_angle && String(lead.pitch_angle).trim()) {
          top.appendChild(createEl('div', 'vault-msg', `Pitch Angle: ${lead.pitch_angle}`));
        }
      }

      const cachedDraft = state.b2bDraftsByLeadId.get(lead.id);
      const parsedStored = lead.last_draft ? parseStoredDraft(lead.last_draft) : { subject: '', body: '' };
      const draftSubject = cachedDraft ? cachedDraft.subject : parsedStored.subject;
      const draftBody = cachedDraft ? cachedDraft.body : parsedStored.body;
      const hasDraft = Boolean(String(draftBody || '').trim());

      if (hasDraft) {
        const draftBox = createEl('div', 'b2b-draft-panel');
        const draftHead = createEl('div', 'vault-item-head');
        draftHead.appendChild(
          createEl('span', 'safety-pill-amber', 'Human-Gated — Review & Send Manually (Never Auto-Sent)')
        );
        draftBox.appendChild(draftHead);

        draftBox.appendChild(createEl('label', 'field-label', 'Subject'));
        const subjInput = createEl('input', 'search-input discover-input');
        subjInput.type = 'text';
        subjInput.value = draftSubject || '';
        subjInput.placeholder = 'Outreach subject…';
        draftBox.appendChild(subjInput);

        draftBox.appendChild(createEl('label', 'field-label', 'Draft Body (Editable)'));
        const bodyArea = createEl('textarea', 'draft-textarea');
        bodyArea.rows = 5;
        bodyArea.value = draftBody;
        draftBox.appendChild(bodyArea);

        const markDraftDirty = () => {
          state.b2bDraftDirtyIds.add(lead.id);
          state.b2bDraftsByLeadId.set(lead.id, {
            subject: subjInput.value,
            body: bodyArea.value,
            requires_human_send: true,
          });
        };
        subjInput.addEventListener('input', markDraftDirty);
        bodyArea.addEventListener('input', markDraftDirty);

        const draftActions = createEl('div', 'inline-actions');
        const copyBtn = createEl('button', 'btn btn-sm', 'Copy Draft');
        copyBtn.type = 'button';
        copyBtn.addEventListener('click', () => copyB2bDraft(subjInput.value.trim(), bodyArea.value, copyBtn));

        const saveDraftBtn = createEl('button', 'btn btn-primary btn-sm', 'Save Draft');
        saveDraftBtn.type = 'button';
        saveDraftBtn.addEventListener('click', () => {
          const s = subjInput.value.trim();
          const b = bodyArea.value.trim();
          const combined = s ? `Subject: ${s}\n\n${b}` : b;
          saveB2bLeadEdit(lead.id, { last_draft: combined }, saveDraftBtn);
        });

        draftActions.appendChild(copyBtn);
        draftActions.appendChild(saveDraftBtn);
        draftBox.appendChild(draftActions);
        top.appendChild(draftBox);
      }

      card.appendChild(top);

      if (!isEditing) {
        const footer = createEl('div', 'resume-card-footer');
        const stageSel = createEl('select', 'b2b-stage-select');
        stageSel.setAttribute('aria-label', `Stage for ${lead.organization || lead.id}`);
        for (const [k, label] of Object.entries(B2B_STAGE_LABELS)) {
          const opt = createEl('option', '', label);
          opt.value = k;
          stageSel.appendChild(opt);
        }
        stageSel.value = B2B_STAGE_LABELS[lead.stage] ? lead.stage : 'prospect';
        stageSel.addEventListener('change', () => updateB2bLeadStage(lead.id, stageSel.value));
        footer.appendChild(stageSel);

        const actions = createEl('div', 'inline-actions');
        const editBtn = createEl('button', 'btn btn-sm', 'Edit');
        editBtn.type = 'button';
        editBtn.addEventListener('click', () => {
          state.editingB2bLeadId = lead.id;
          renderB2bCrmSection();
        });
        actions.appendChild(editBtn);

        const draftBtn = createEl('button', 'btn btn-primary btn-sm', hasDraft ? 'Regenerate Pitch' : 'Draft B2B Pitch');
        draftBtn.type = 'button';
        draftBtn.addEventListener('click', () => draftB2bPitch(lead, draftBtn));
        actions.appendChild(draftBtn);

        const delBtn = createEl('button', 'btn btn-sm btn-danger-ghost', 'Delete');
        delBtn.type = 'button';
        bindTwoClickDelete(delBtn, () => deleteB2bLead(lead.id, delBtn));
        actions.appendChild(delBtn);

        footer.appendChild(actions);
        card.appendChild(footer);
      }

      listEl.appendChild(card);
    }
  }

  // --- Reusable Candidate Answer Vault (Local-Only SQLite) -----------------
  const ANSWER_STATUS_META = {
    verified: { label: 'Verified', cls: 'answer-status-verified' },
    needs_input: { label: 'Needs Input', cls: 'answer-status-needs_input' },
    skip_always: { label: 'Skip Always', cls: 'answer-status-skip_always' },
  };

  const ANSWER_CATEGORIES = [
    'engineering',
    'compliance',
    'compensation',
    'relocation',
    'accreditation',
    'motivation',
    'custom',
  ];

  function showAnswersFeedback(message, isError) {
    const feedback = $('answers-feedback');
    if (!feedback) return;
    feedback.textContent = String(message || '');
    feedback.classList.toggle('is-error', Boolean(isError));
    feedback.classList.remove('hidden');
  }

  async function fetchCandidateAnswers() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/answers', { cache: 'no-cache' });
      if (!resp.ok) return;
      const body = await resp.json();
      state.candidateAnswers = Array.isArray(body.answers) ? body.answers : [];
      state.candidateAnswersSummary = body.summary || null;
      renderAnswersView();
    } catch (_) {}
  }

  async function createCandidateAnswer() {
    if (state.mode !== 'local_live') return;
    const patternEl = $('answers-new-pattern');
    const catEl = $('answers-new-category');
    const statusEl = $('answers-new-status');
    const textEl = $('answers-new-text');
    const notesEl = $('answers-new-notes');
    const submitBtn = $('answers-new-submit');

    const questionPattern = patternEl ? patternEl.value.trim() : '';
    const category = catEl ? catEl.value.trim() : 'custom';
    const status = statusEl ? statusEl.value.trim() : 'needs_input';
    const answerText = textEl ? textEl.value : '';
    const notes = notesEl ? notesEl.value.trim() : '';

    if (!questionPattern) {
      showAnswersFeedback('Question pattern is required.', true);
      if (patternEl) patternEl.focus();
      return;
    }
    if (status === 'verified' && !answerText.trim()) {
      showAnswersFeedback('Status "Verified" requires non-empty answer text.', true);
      if (textEl) textEl.focus();
      return;
    }

    if (submitBtn) {
      submitBtn.disabled = true;
      submitBtn.textContent = 'Saving…';
    }

    try {
      const resp = await fetch('/api/answers', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          question_pattern: questionPattern,
          category,
          status,
          answer_text: answerText,
          notes,
        }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      if (patternEl) patternEl.value = '';
      if (catEl) catEl.value = 'custom';
      if (statusEl) statusEl.value = 'needs_input';
      if (textEl) textEl.value = '';
      if (notesEl) notesEl.value = '';
      state.answersCreateOpen = false;
      $('answers-create-form')?.classList.add('hidden');
      saveUiState();

      showAnswersFeedback(`Saved reusable question "${body.answer?.question_pattern || questionPattern}".`, false);
      await fetchCandidateAnswers();
    } catch (err) {
      showAnswersFeedback(`Failed to add question: ${err.message || err}`, true);
    } finally {
      if (submitBtn) {
        submitBtn.disabled = false;
        submitBtn.textContent = 'Save Question';
      }
    }
  }

  async function saveInlineAnswerEdit(answerId, patch, saveBtn) {
    if (state.mode !== 'local_live' || !answerId) return;
    if (patch.status === 'verified' && !String(patch.answer_text || '').trim()) {
      showAnswersFeedback('Status "Verified" requires non-empty answer text.', true);
      return;
    }

    if (saveBtn) {
      saveBtn.disabled = true;
      saveBtn.textContent = 'Saving…';
    }

    try {
      const resp = await fetch(`/api/answers/${encodeURIComponent(answerId)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(patch),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      state.editingAnswerId = '';
      showAnswersFeedback(`Updated "${body.answer?.question_pattern || answerId}" (${patch.status}).`, false);
      await fetchCandidateAnswers();
    } catch (err) {
      showAnswersFeedback(`Update failed: ${err.message || err}`, true);
      if (saveBtn) {
        saveBtn.disabled = false;
        saveBtn.textContent = 'Save';
      }
    }
  }

  async function deleteCandidateAnswer(answerId, delBtn) {
    if (state.mode !== 'local_live' || !answerId) return;
    if (delBtn) {
      delBtn.disabled = true;
      delBtn.textContent = 'Deleting…';
    }

    try {
      const resp = await fetch(`/api/answers/${encodeURIComponent(answerId)}`, {
        method: 'DELETE',
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      if (state.editingAnswerId === answerId) state.editingAnswerId = '';
      showAnswersFeedback(`Deleted answer "${answerId}" from local SQLite vault.`, false);
      await fetchCandidateAnswers();
    } catch (err) {
      showAnswersFeedback(`Delete failed: ${err.message || err}`, true);
      if (delBtn) {
        delBtn.disabled = false;
        delBtn.textContent = 'Delete';
      }
    }
  }

  async function copyVerifiedAnswersForSwarm() {
    const verified = state.candidateAnswers.filter(
      (a) => a && String(a.status || '').toLowerCase() === 'verified' && String(a.answer_text || '').trim()
    );
    if (!verified.length) {
      showAnswersFeedback('No verified answers yet. Edit and mark at least one answer as Verified first.', true);
      return;
    }

    const byCategory = new Map();
    for (const a of verified) {
      const cat = String(a.category || 'custom');
      if (!byCategory.has(cat)) byCategory.set(cat, []);
      byCategory.get(cat).push(a);
    }

    const lines = [
      '# Verified Candidate Answers (Local-Only Swarm Context)',
      '',
      'Use ONLY these verified answers verbatim or adapted faithfully. Pause on any question not covered below.',
      '',
    ];
    for (const [cat, items] of Array.from(byCategory.entries()).sort((a, b) => a[0].localeCompare(b[0]))) {
      lines.push(`## ${cat.charAt(0).toUpperCase()}${cat.slice(1)}`, '');
      for (const item of items) {
        lines.push(`- **${item.question_pattern}** (${item.id})`);
        lines.push(`  - Answer: ${item.answer_text}`);
        if (item.notes && String(item.notes).trim()) {
          lines.push(`  - Notes: ${item.notes}`);
        }
      }
      lines.push('');
    }
    const markdown = lines.join('\n');

    let copied = false;
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        await navigator.clipboard.writeText(markdown);
        copied = true;
      }
    } catch (_) {
      copied = false;
    }

    if (!copied) {
      try {
        const ta = document.createElement('textarea');
        ta.value = markdown;
        ta.setAttribute('readonly', '');
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        copied = document.execCommand('copy');
        ta.remove();
      } catch (_) {
        copied = false;
      }
    }

    const copyBtn = $('answers-copy-swarm');
    if (copied) {
      showAnswersFeedback(`Copied ${verified.length} verified answer(s) as Markdown to clipboard for Swarm use.`, false);
      if (copyBtn) {
        copyBtn.textContent = 'Copied Verified Answers ✓';
        setTimeout(() => {
          if (copyBtn) copyBtn.textContent = 'Copy Verified Answers for Swarm';
        }, 2200);
      }
    } else {
      showAnswersFeedback('Clipboard write was blocked by browser permissions.', true);
    }
  }

  function filteredCandidateAnswers() {
    const f = state.answersFilters;
    const q = String(f.search || '').trim().toLowerCase();
    const statusRank = { needs_input: 0, verified: 1, skip_always: 2 };
    return state.candidateAnswers
      .filter((a) => {
        if (!a || typeof a !== 'object') return false;
        if (f.category && f.category !== 'all' && String(a.category || '').toLowerCase() !== f.category) {
          return false;
        }
        if (f.status && f.status !== 'all' && String(a.status || '').toLowerCase() !== f.status) {
          return false;
        }
        if (q) {
          const blob = [a.id, a.category, a.question_pattern, a.answer_text, a.notes].join(' ').toLowerCase();
          if (!blob.includes(q)) return false;
        }
        return true;
      })
      .slice()
      .sort((a, b) => {
        const ra = statusRank[String(a.status || 'needs_input').toLowerCase()] ?? 9;
        const rb = statusRank[String(b.status || 'needs_input').toLowerCase()] ?? 9;
        if (ra !== rb) return ra - rb;
        return Number(b.hit_count || 0) - Number(a.hit_count || 0) || String(a.question_pattern || '').localeCompare(String(b.question_pattern || ''));
      });
  }

  function renderAnswersView(opts) {
    const isLive = state.mode === 'local_live';
    const staticNotice = $('answers-static-notice');
    const liveWrap = $('answers-live-wrap');
    const countPill = $('answers-count-pill');
    const statVerified = $('answers-stat-verified');
    const statNeeds = $('answers-stat-needs-input');
    const statTotal = $('answers-stat-total');

    if (staticNotice) staticNotice.classList.toggle('hidden', isLive);
    if (liveWrap) liveWrap.classList.toggle('hidden', !isLive);

    const all = Array.isArray(state.candidateAnswers) ? state.candidateAnswers : [];
    const summary = state.candidateAnswersSummary || {
      total: all.length,
      verified: all.filter((a) => String(a?.status || '').toLowerCase() === 'verified').length,
      needs_input: all.filter((a) => String(a?.status || '').toLowerCase() === 'needs_input').length,
    };

    if (statVerified) {
      statVerified.textContent = `Verified: ${isLive ? (summary.verified ?? 0) : 0}`;
      statVerified.classList.toggle('is-active', state.answersFilters.status === 'verified');
    }
    if (statNeeds) {
      statNeeds.textContent = `Needs Input: ${isLive ? (summary.needs_input ?? 0) : 0}`;
      statNeeds.classList.toggle('is-active', state.answersFilters.status === 'needs_input');
    }
    if (statTotal) {
      statTotal.textContent = `Total: ${isLive ? (summary.total ?? all.length) : 0}`;
      statTotal.classList.toggle('is-active', state.answersFilters.status === 'all');
    }
    if (countPill) {
      const totalCount = summary.total ?? all.length;
      countPill.textContent = String(totalCount);
      countPill.classList.toggle('hidden', !isLive || totalCount === 0);
    }

    if (!isLive) return;

    // Never clobber an open inline editor during background 15s Live Sync.
    if (opts && opts.preserveInlineEditor && state.editingAnswerId) {
      return;
    }

    const listEl = $('answers-list');
    if (!listEl) return;
    listEl.replaceChildren();

    const rows = filteredCandidateAnswers();
    if (!rows.length) {
      listEl.appendChild(
        createEl('div', 'vault-item', 'No candidate answers match your current filter. Click "+ Add Question" to add one.')
      );
      return;
    }

    let focusEditorEl = null;

    for (const ans of rows) {
      const stKey = String(ans.status || 'needs_input').toLowerCase();
      const stMeta = ANSWER_STATUS_META[stKey] || ANSWER_STATUS_META.needs_input;
      const isEditing = Boolean(ans.id) && ans.id === state.editingAnswerId;

      const card = createEl('article', `answer-card is-${stKey}`);
      const top = document.createElement('div');

      const head = createEl('div', 'vault-item-head');
      const leftBadges = createEl('div', 'role-meta');
      leftBadges.appendChild(createEl('span', 'chip', ans.category || 'custom'));
      leftBadges.appendChild(createEl('span', `policy-badge ${stMeta.cls}`, stMeta.label));
      head.appendChild(leftBadges);

      const hits = Number(ans.hit_count || 0);
      head.appendChild(createEl('span', 'chip tabular', `Seen in ${hits}x apps`));
      top.appendChild(head);

      if (!isEditing) {
        top.appendChild(createEl('h4', 'answer-pattern', ans.question_pattern || ans.id));
      }

      if (isEditing) {
        const editor = createEl('div', 'answer-inline-editor');
        editor.addEventListener('keydown', (e) => {
          if (e.key === 'Escape') {
            state.editingAnswerId = '';
            renderAnswersView();
          }
        });

        editor.appendChild(createEl('label', 'field-label', 'Question Pattern'));
        const patternInput = createEl('input', 'search-input discover-input');
        patternInput.type = 'text';
        patternInput.value = ans.question_pattern || '';
        editor.appendChild(patternInput);

        const grid = createEl('div', 'answer-inline-grid');
        const catWrap = createEl('div', 'discover-field');
        catWrap.appendChild(createEl('label', 'field-label', 'Category'));
        const catSel = createEl('select', 'discover-select');
        for (const cat of ANSWER_CATEGORIES) {
          const opt = createEl('option', '', cat.charAt(0).toUpperCase() + cat.slice(1));
          opt.value = cat;
          catSel.appendChild(opt);
        }
        catSel.value = ANSWER_CATEGORIES.includes(ans.category) ? ans.category : 'custom';
        catWrap.appendChild(catSel);
        grid.appendChild(catWrap);

        const stWrap = createEl('div', 'discover-field');
        stWrap.appendChild(createEl('label', 'field-label', 'Status'));
        const stSel = createEl('select', 'discover-select');
        for (const [k, meta] of Object.entries(ANSWER_STATUS_META)) {
          const opt = createEl('option', '', meta.label);
          opt.value = k;
          stSel.appendChild(opt);
        }
        stSel.value = ANSWER_STATUS_META[stKey] ? stKey : 'needs_input';
        let userManuallyChangedStatus = false;
        stSel.addEventListener('change', () => {
          userManuallyChangedStatus = true;
        });
        stWrap.appendChild(stSel);
        grid.appendChild(stWrap);
        editor.appendChild(grid);

        editor.appendChild(createEl('label', 'field-label', 'Answer Text'));
        const textArea = createEl('textarea', 'draft-textarea app-edit-textarea');
        textArea.rows = 3;
        textArea.value = ans.answer_text || '';
        textArea.placeholder = 'Type your verified canonical answer (auto-switches status to Verified)…';
        textArea.addEventListener('input', () => {
          if (!userManuallyChangedStatus && stSel.value === 'needs_input' && textArea.value.trim().length > 0) {
            stSel.value = 'verified';
          }
        });
        editor.appendChild(textArea);
        focusEditorEl = textArea;

        editor.appendChild(createEl('label', 'field-label', 'Notes'));
        const notesInput = createEl('input', 'search-input discover-input');
        notesInput.type = 'text';
        notesInput.value = ans.notes || '';
        notesInput.placeholder = 'Optional tailoring notes…';
        editor.appendChild(notesInput);

        const editActions = createEl('div', 'draft-actions');
        editActions.appendChild(createEl('span', 'card-desc', 'Esc to cancel · Typing an answer auto-selects Verified.'));
        const btns = createEl('div', 'inline-actions');

        const cancelBtn = createEl('button', 'btn btn-sm', 'Cancel');
        cancelBtn.type = 'button';
        cancelBtn.addEventListener('click', () => {
          state.editingAnswerId = '';
          renderAnswersView();
        });

        const saveBtn = createEl('button', 'btn btn-primary btn-sm', 'Save');
        saveBtn.type = 'button';
        saveBtn.addEventListener('click', () => {
          const trimmedPattern = patternInput.value.trim();
          saveInlineAnswerEdit(
            ans.id,
            {
              question_pattern: trimmedPattern || ans.question_pattern,
              category: catSel.value,
              status: stSel.value,
              answer_text: textArea.value,
              notes: notesInput.value.trim(),
            },
            saveBtn
          );
        });

        btns.appendChild(cancelBtn);
        btns.appendChild(saveBtn);
        editActions.appendChild(btns);
        editor.appendChild(editActions);
        top.appendChild(editor);
      } else {
        const answerText = String(ans.answer_text || '').trim();
        if (answerText) {
          top.appendChild(createEl('div', 'answer-body', answerText));
        } else {
          top.appendChild(
            createEl('div', 'answer-placeholder', 'Needs your verified answer — swarm will pause rather than guess')
          );
        }
        if (ans.notes && String(ans.notes).trim()) {
          top.appendChild(createEl('div', 'vault-msg', `Notes: ${ans.notes}`));
        }
      }

      card.appendChild(top);

      if (!isEditing) {
        const footer = createEl('div', 'resume-card-footer');
        footer.appendChild(
          createEl(
            'span',
            'card-desc tabular',
            ans.updated_at ? `Updated ${formatLocalTimestamp(ans.updated_at)}` : ans.id
          )
        );
        const actions = createEl('div', 'inline-actions');
        const editBtn = createEl('button', 'btn btn-sm', 'Edit');
        editBtn.type = 'button';
        editBtn.addEventListener('click', () => {
          state.editingAnswerId = ans.id;
          renderAnswersView();
        });
        const delBtn = createEl('button', 'btn btn-sm btn-danger-ghost', 'Delete');
        delBtn.type = 'button';
        bindTwoClickDelete(delBtn, () => deleteCandidateAnswer(ans.id, delBtn));
        actions.appendChild(editBtn);
        actions.appendChild(delBtn);
        footer.appendChild(actions);
        card.appendChild(footer);
      }

      listEl.appendChild(card);
    }

    if (focusEditorEl) {
      requestAnimationFrame(() => focusEditorEl.focus());
    }
  }

  // --- Antigravity Gemini Swarm & Chat Hub ---------------------------------
  function showSwarmFeedback(message, isError) {
    const feedback = $('swarm-feedback');
    if (!feedback) return;
    feedback.textContent = String(message || '');
    feedback.classList.toggle('is-error', Boolean(isError));
    feedback.classList.remove('hidden');
  }

  async function fetchSwarmStatus() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/swarm/status', { cache: 'no-cache' });
      if (!resp.ok) return;
      const data = await resp.json();
      state.swarmStatus = data;
      renderSwarmView();
    } catch (_) {}
  }

  async function sendSwarmChat(action, overrideMessage) {
    if (state.mode !== 'local_live') return;
    const inputEl = $('swarm-chat-input');
    const sendBtn = $('swarm-chat-send');
    const dispatchBtn = $('swarm-dispatch-btn');
    const message = typeof overrideMessage === 'string'
      ? overrideMessage.trim()
      : (inputEl ? inputEl.value.trim() : '');

    if (!message) {
      showSwarmFeedback('Enter a prompt before sending to the HuntOS Swarm Co-Pilot.', true);
      if (inputEl) inputEl.focus();
      return;
    }

    if (sendBtn) sendBtn.disabled = true;
    if (dispatchBtn) dispatchBtn.disabled = true;
    if (action === 'spawn_antigravity' && dispatchBtn) {
      dispatchBtn.textContent = 'Dispatching…';
    } else if (sendBtn) {
      sendBtn.textContent = 'Sending…';
    }

    if (inputEl && typeof overrideMessage !== 'string') {
      inputEl.value = '';
    }
    state.swarmPendingPrompt = message;
    renderSwarmChatLog(Array.isArray(state.swarmStatus?.messages) ? state.swarmStatus.messages : []);

    try {
      const resp = await fetch('/api/swarm/chat', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ message, action: action || 'chat' }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      state.swarmPendingPrompt = '';
      if (body.spawned_conversation_id) {
        showSwarmFeedback(
          `Dispatched to Antigravity Swarm (conversation://${body.spawned_conversation_id}).`,
          false
        );
      } else {
        showSwarmFeedback('Co-Pilot response persisted to SQLite.', false);
      }
      await fetchSwarmStatus();
    } catch (err) {
      state.swarmPendingPrompt = '';
      renderSwarmChatLog(Array.isArray(state.swarmStatus?.messages) ? state.swarmStatus.messages : []);
      showSwarmFeedback(`Swarm chat failed: ${err.message || err}`, true);
    } finally {
      if (sendBtn) {
        sendBtn.disabled = false;
        sendBtn.textContent = 'Send to Co-Pilot';
      }
      if (dispatchBtn) {
        dispatchBtn.disabled = false;
        dispatchBtn.textContent = 'Dispatch to Antigravity Swarm';
      }
    }
  }

  async function submitSwarmProposal() {
    if (state.mode !== 'local_live') return;
    const titleEl = $('swarm-improve-title');
    const areaEl = $('swarm-improve-area');
    const rationaleEl = $('swarm-improve-rationale');
    const dispatchEl = $('swarm-improve-dispatch');
    const submitBtn = $('swarm-improve-submit');

    const title = titleEl ? titleEl.value.trim() : '';
    const targetArea = areaEl ? areaEl.value.trim() : 'ui';
    const rationale = rationaleEl ? rationaleEl.value.trim() : '';
    const dispatchToAg = Boolean(dispatchEl && dispatchEl.checked);

    if (!title) {
      showSwarmFeedback('Proposal title is required.', true);
      if (titleEl) titleEl.focus();
      return;
    }
    if (!rationale) {
      showSwarmFeedback('Proposal rationale is required.', true);
      if (rationaleEl) rationaleEl.focus();
      return;
    }

    if (submitBtn) {
      submitBtn.disabled = true;
      submitBtn.textContent = 'Queueing…';
    }

    try {
      const resp = await fetch('/api/swarm/self-improve', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          title,
          rationale,
          target_area: targetArea,
          dispatch_to_antigravity: dispatchToAg,
        }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      if (titleEl) titleEl.value = '';
      if (rationaleEl) rationaleEl.value = '';
      if (dispatchEl) dispatchEl.checked = false;
      const cid = body.dispatched_conversation_id;
      showSwarmFeedback(
        cid
          ? `Queued PR-gated proposal "${title}" and dispatched to conversation://${cid}.`
          : `Queued PR-gated proposal "${title}" (branch + CI + PR review required).`,
        false
      );
      await fetchSwarmStatus();
    } catch (err) {
      showSwarmFeedback(`Self-improvement queue error: ${err.message || err}`, true);
    } finally {
      if (submitBtn) {
        submitBtn.disabled = false;
        submitBtn.textContent = 'Queue PR-Gated Improvement';
      }
    }
  }

  function truncate(text, max) {
    const s = String(text ?? '');
    return s.length > max ? `${s.slice(0, max - 1)}…` : s;
  }

  // --- Private Dabney.moe fundraising workspace ---------------------------
  const FUND_STAGE_LABELS = {
    research: 'Research',
    shortlisted: 'Shortlisted',
    draft_ready: 'Draft Ready',
    contacted: 'Contacted',
    in_conversation: 'In Conversation',
    passed: 'Passed',
  };
  const FUND_CHANNEL_LABELS = { email: 'Email', linkedin: 'LinkedIn', firm_form: 'Firm form' };

  function showFundFeedback(message, isError) {
    const el = $('fund-feedback');
    if (!el) return;
    el.textContent = String(message || '');
    el.classList.toggle('is-error', Boolean(isError));
    el.classList.remove('hidden');
  }

  function applyFundraisingPayload(body) {
    state.fundraisingFirms = Array.isArray(body.firms) ? body.firms : [];
    state.fundraisingSummary = body.summary || null;
    state.fundraisingToday = typeof body.today === 'string' ? body.today : '';
    state.fundraisingLoaded = true;
  }

  async function fundraisingRequest(url, init) {
    const resp = await fetch(url, { cache: 'no-cache', ...init });
    const body = await resp.json().catch(() => ({}));
    if (!resp.ok) throw new Error(body.error || `HTTP ${resp.status}`);
    return body;
  }

  async function fetchFundraising() {
    try {
      applyFundraisingPayload(await fundraisingRequest('/api/fundraising'));
    } catch (err) {
      showFundFeedback(`Could not load fundraising workspace: ${err.message || err}`, true);
    }
    renderFundraisingView();
  }

  async function importFundraisingFile(file) {
    try {
      const text = await file.text();
      const body = await fundraisingRequest('/api/fundraising/import', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: text,
      });
      const r = body.report || {};
      showFundFeedback(
        `Imported ${r.firms_in_file ?? 0} firms: ${r.inserted ?? 0} new, ${r.updated ?? 0} updated, ${r.unchanged ?? 0} unchanged, ` +
          `${r.contacts_added ?? 0} contacts added, ${r.drafts_added ?? 0} drafts added, ${r.drafts_kept ?? 0} edited drafts kept.`,
        false
      );
    } catch (err) {
      showFundFeedback(`Import rejected, nothing was saved: ${err.message || err}`, true);
    }
    await fetchFundraising();
  }

  function replaceFundraisingFirm(firm) {
    if (!firm || !firm.id) return;
    const idx = state.fundraisingFirms.findIndex((f) => f.id === firm.id);
    if (idx >= 0) state.fundraisingFirms[idx] = firm;
    else state.fundraisingFirms.push(firm);
  }

  async function patchFundraisingFirm(id, patch, btn) {
    if (btn) btn.disabled = true;
    try {
      const body = await fundraisingRequest(`/api/fundraising/firms/${encodeURIComponent(id)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(patch),
      });
      state.fundraisingDirtyIds.delete(id);
      replaceFundraisingFirm(body.firm);
      showFundFeedback('Saved. Nothing was sent.', false);
      await fetchFundraising();
    } catch (err) {
      showFundFeedback(`Not saved: ${err.message || err}`, true);
      if (btn) btn.disabled = false;
    }
  }

  async function saveFundraisingDraft(id, channel, subject, bodyText, btn) {
    if (btn) btn.disabled = true;
    try {
      const body = await fundraisingRequest(`/api/fundraising/firms/${encodeURIComponent(id)}/drafts`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ channel, subject, body: bodyText }),
      });
      state.fundraisingDirtyIds.delete(id);
      replaceFundraisingFirm(body.firm);
      showFundFeedback('Draft saved locally. Nothing was sent.', false);
      await fetchFundraising();
    } catch (err) {
      showFundFeedback(`Draft not saved: ${err.message || err}`, true);
      if (btn) btn.disabled = false;
    }
  }

  function isFundFollowUpDue(firm) {
    const today = state.fundraisingToday;
    return Boolean(
      today &&
        firm.follow_up_on &&
        firm.follow_up_on <= today &&
        firm.stage !== 'passed' &&
        firm.suppression?.state !== 'do_not_contact'
    );
  }

  function filteredFundraisingFirms() {
    const q = state.fundraisingFilters.search.trim().toLowerCase();
    const stage = state.fundraisingFilters.stage;
    return state.fundraisingFirms.filter((f) => {
      if (stage === 'follow_up_due' && !isFundFollowUpDue(f)) return false;
      if (stage === 'do_not_contact' && f.suppression?.state !== 'do_not_contact') return false;
      if (stage !== 'all' && stage !== 'follow_up_due' && stage !== 'do_not_contact' && f.stage !== stage) {
        return false;
      }
      if (!q) return true;
      const hay = [f.name, f.location, f.thesis, f.fit, f.stage_focus, ...(f.contacts || []).map((c) => `${c.name} ${c.title}`)]
        .join(' ')
        .toLowerCase();
      return hay.includes(q);
    });
  }

  function fundLink(label, url) {
    const href = safeUrl(url);
    if (!href) return createEl('span', '', label);
    const a = createEl('a', 'link-a', label);
    a.href = href;
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    return a;
  }

  function fundField(label, value) {
    const p = createEl('p', 'fund-field');
    p.appendChild(createEl('strong', '', `${label}: `));
    p.appendChild(document.createTextNode(String(value)));
    return p;
  }

  function fundSelect(label, options, value) {
    const wrap = createEl('label', 'discover-field');
    wrap.appendChild(createEl('span', 'field-label', label));
    const sel = createEl('select', 'discover-select');
    for (const [v, text] of options) {
      const opt = createEl('option', '', text);
      opt.value = v;
      sel.appendChild(opt);
    }
    sel.value = value;
    wrap.appendChild(sel);
    return { wrap, input: sel };
  }

  function fundInput(label, value, type) {
    const wrap = createEl('label', 'discover-field');
    wrap.appendChild(createEl('span', 'field-label', label));
    const inp = createEl('input', 'search-input discover-input');
    inp.type = type || 'text';
    inp.value = value || '';
    wrap.appendChild(inp);
    return { wrap, input: inp };
  }

  function renderFundraisingFirm(firm) {
    const suppressed = firm.suppression?.state === 'do_not_contact';
    const due = isFundFollowUpDue(firm);
    const card = createEl('article', 'fund-card');
    card.classList.toggle('is-suppressed', suppressed);
    card.classList.toggle('is-due', due);
    const markDirty = () => state.fundraisingDirtyIds.add(firm.id);
    card.addEventListener('input', markDirty);
    card.addEventListener('change', markDirty);

    const head = createEl('div', 'fund-card-head');
    head.appendChild(createEl('span', 'fund-card-title', firm.name || firm.id));
    const badges = createEl('div', 'fund-badges');
    badges.appendChild(createEl('span', 'fund-stage', FUND_STAGE_LABELS[firm.stage] || firm.stage));
    if (firm.preferred_channel) {
      badges.appendChild(createEl('span', 'chip', `Preferred: ${FUND_CHANNEL_LABELS[firm.preferred_channel] || firm.preferred_channel}`));
    }
    if (due) badges.appendChild(createEl('span', 'fund-due', `Follow up ${firm.follow_up_on}`));
    if (suppressed) badges.appendChild(createEl('span', 'fund-dnc', 'Do not contact'));
    if (!(firm.contacts || []).length) badges.appendChild(createEl('span', 'fund-due', 'Missing channel'));
    head.appendChild(badges);
    card.appendChild(head);

    if (suppressed) card.appendChild(fundField('Do-not-contact reason', firm.suppression.reason || ''));
    if (firm.website) {
      const p = createEl('p', 'fund-field');
      p.appendChild(createEl('strong', '', 'Website: '));
      p.appendChild(fundLink(firm.website, firm.website));
      card.appendChild(p);
    }
    if (firm.location) card.appendChild(fundField('Location', firm.location));
    if (firm.stage_focus) card.appendChild(fundField('Stage focus', firm.stage_focus));
    if (firm.thesis) card.appendChild(fundField('Thesis', firm.thesis));
    if (firm.fit) card.appendChild(fundField('Fit', firm.fit));
    if (firm.caveat) card.appendChild(fundField('Caveat', firm.caveat));
    if (firm.verified_on) card.appendChild(fundField('Verified', firm.verified_on));
    if (firm.next_action) card.appendChild(fundField('Next action', firm.next_action));

    const contacts = createEl('details', 'fund-section');
    contacts.open = true;
    contacts.appendChild(createEl('summary', '', `Contacts (${(firm.contacts || []).length})`));
    const cList = createEl('ul', 'fund-list');
    for (const c of firm.contacts || []) {
      const li = createEl('li');
      li.appendChild(document.createTextNode(`${c.name}${c.title ? `, ${c.title}` : ''} · ${FUND_CHANNEL_LABELS[c.channel] || c.channel}: `));
      li.appendChild(c.channel === 'email' ? createEl('span', 'chip', c.route) : fundLink(c.route, c.route));
      li.appendChild(document.createTextNode(` · verified ${c.verified_on} · `));
      li.appendChild(fundLink('source', c.source_url));
      cList.appendChild(li);
    }
    if (!(firm.contacts || []).length) cList.appendChild(createEl('li', '', 'No published contact route recorded.'));
    contacts.appendChild(cList);
    card.appendChild(contacts);

    if ((firm.sources || []).length) {
      const sources = createEl('details', 'fund-section');
      sources.appendChild(createEl('summary', '', `Sources (${firm.sources.length})`));
      const sList = createEl('ul', 'fund-list');
      for (const s of firm.sources) {
        const li = createEl('li');
        li.appendChild(fundLink(s.label || s.url, s.url));
        sList.appendChild(li);
      }
      sources.appendChild(sList);
      card.appendChild(sources);
    }

    const channels = [...new Set((firm.contacts || []).map((c) => c.channel))];
    const drafts = createEl('details', 'fund-section');
    drafts.open = true;
    drafts.appendChild(createEl('summary', '', `Unsent drafts (${(firm.drafts || []).length})`));
    const draftChannels = [...new Set([...(firm.drafts || []).map((d) => d.channel), ...channels])];
    for (const channel of draftChannels) {
      const existing = (firm.drafts || []).find((d) => d.channel === channel) || { subject: '', body: '' };
      const box = createEl('div', 'fund-draft');
      box.classList.toggle('is-preferred', channel === firm.preferred_channel);
      box.appendChild(createEl('span', 'field-label', `${FUND_CHANNEL_LABELS[channel] || channel} draft${channel === firm.preferred_channel ? ' (preferred)' : ''}`));
      const subj = createEl('input', 'search-input discover-input');
      subj.type = 'text';
      subj.placeholder = 'Subject';
      subj.value = existing.subject || '';
      subj.setAttribute('aria-label', `${firm.name} ${channel} subject`);
      const body = createEl('textarea', 'draft-textarea');
      body.rows = 6;
      body.value = existing.body || '';
      body.setAttribute('aria-label', `${firm.name} ${channel} draft body`);
      box.appendChild(subj);
      box.appendChild(body);
      const actions = createEl('div', 'inline-actions');
      const copyBtn = createEl('button', 'btn btn-sm', 'Copy');
      copyBtn.type = 'button';
      copyBtn.addEventListener('click', async () => {
        const text = subj.value.trim() ? `Subject: ${subj.value.trim()}\n\n${body.value}` : body.value;
        try {
          await navigator.clipboard.writeText(text);
          showFundFeedback('Copied. Review and send it yourself outside HuntOS.', false);
        } catch (_) {
          showFundFeedback('Clipboard write was blocked by browser permissions.', true);
        }
      });
      const saveBtn = createEl('button', 'btn btn-primary btn-sm', 'Save draft');
      saveBtn.type = 'button';
      saveBtn.disabled = suppressed;
      saveBtn.addEventListener('click', () => saveFundraisingDraft(firm.id, channel, subj.value, body.value, saveBtn));
      actions.appendChild(copyBtn);
      actions.appendChild(saveBtn);
      box.appendChild(actions);
      drafts.appendChild(box);
    }
    if (!draftChannels.length) drafts.appendChild(createEl('p', 'fund-field', 'Add a sourced contact route before drafting.'));
    card.appendChild(drafts);

    const controls = createEl('div', 'fund-controls');
    const stageSel = fundSelect('Stage', Object.entries(FUND_STAGE_LABELS), firm.stage);
    const channelSel = fundSelect(
      'Preferred channel',
      [['', 'None'], ...channels.map((c) => [c, FUND_CHANNEL_LABELS[c] || c])],
      firm.preferred_channel || ''
    );
    const followUp = fundInput('Follow-up date', firm.follow_up_on || '', 'date');
    const nextAction = fundInput('Next action', firm.next_action || '');
    const dnc = fundInput('Do-not-contact reason', suppressed ? firm.suppression.reason : '');
    dnc.input.placeholder = 'Leave empty to allow contact';
    for (const f of [stageSel, channelSel, followUp, nextAction, dnc]) controls.appendChild(f.wrap);
    card.appendChild(controls);

    const notesWrap = createEl('label', 'discover-field');
    notesWrap.appendChild(createEl('span', 'field-label', 'Notes'));
    const notes = createEl('textarea', 'draft-textarea app-edit-textarea');
    notes.rows = 2;
    notes.value = firm.notes || '';
    notesWrap.appendChild(notes);
    card.appendChild(notesWrap);

    const actions = createEl('div', 'inline-actions');
    const saveBtn = createEl('button', 'btn btn-primary btn-sm', 'Save firm');
    saveBtn.type = 'button';
    saveBtn.addEventListener('click', () => {
      const reason = dnc.input.value.trim();
      patchFundraisingFirm(
        firm.id,
        {
          stage: stageSel.input.value,
          preferred_channel: channelSel.input.value || null,
          follow_up_on: followUp.input.value || null,
          next_action: nextAction.input.value,
          do_not_contact: reason ? reason : null,
          notes: notes.value,
        },
        saveBtn
      );
    });
    actions.appendChild(saveBtn);
    card.appendChild(actions);
    return card;
  }

  function renderFundraisingView(opts) {
    const isLive = state.mode === 'local_live';
    $('fund-static-notice')?.classList.toggle('hidden', isLive);
    $('fund-live-wrap')?.classList.toggle('hidden', !isLive);

    const firms = state.fundraisingFirms;
    const s = state.fundraisingSummary || {};
    const set = (id, text) => {
      const el = $(id);
      if (el) el.textContent = text;
    };
    set('fund-stat-total', `Firms: ${s.total ?? firms.length}`);
    set('fund-stat-shortlisted', `Shortlisted: ${s.shortlisted ?? 0}`);
    set('fund-stat-ready', `Draft ready: ${s.draft_ready ?? 0}`);
    set('fund-stat-contacted', `Contacted: ${(s.contacted ?? 0) + (s.in_conversation ?? 0)}`);
    set('fund-stat-due', `Follow-ups due: ${s.follow_ups_due ?? 0}`);
    set('fund-stat-missing', `Missing channel: ${s.missing_channel ?? 0}`);
    set('fund-stat-dnc', `Do not contact: ${s.do_not_contact ?? 0}`);
    const pill = $('fundraising-count-pill');
    if (pill) {
      const due = s.follow_ups_due ?? 0;
      pill.textContent = String(due);
      pill.classList.toggle('hidden', !isLive || due === 0);
    }

    const list = $('fund-firm-list');
    if (!isLive || !list) return;
    if (opts && opts.preserveEditing && state.fundraisingDirtyIds.size > 0) return;
    list.replaceChildren();
    if (!state.fundraisingLoaded) {
      list.appendChild(createEl('div', 'vault-item', 'Loading fundraising workspace…'));
      return;
    }
    const rows = filteredFundraisingFirms();
    if (!rows.length) {
      list.appendChild(
        createEl('div', 'vault-item', firms.length ? 'No firms match this filter.' : 'No firms yet. Import a research JSON file to begin.')
      );
      return;
    }
    for (const firm of rows) list.appendChild(renderFundraisingFirm(firm));
  }

  function createEl(tag, className, text) {
    const el = document.createElement(tag);
    if (className) el.className = className;
    if (text !== undefined && text !== null) el.textContent = String(text);
    return el;
  }

  const POLICY_META = {
    allowed: { label: 'Allowed', cls: 'policy-allowed' },
    blocked_recruiter_lock: { label: 'RecruiterLock', cls: 'policy-blocked_recruiter_lock' },
    blocked_rolling_cap: { label: 'RollingCap', cls: 'policy-blocked_rolling_cap' },
    already_tracked: { label: 'Already Tracked', cls: 'policy-already_tracked' },
  };

  function discoverItemKey(item) {
    const slug = String(item?.company_slug || item?.company || '').trim().toLowerCase();
    const req = String(item?.req_id || item?.id || '').trim().toLowerCase();
    return `${slug}::${req}`;
  }

  function showThreadsFeedback(message, isError) {
    const feedback = $('threads-feedback');
    if (!feedback) return;
    feedback.textContent = String(message || '');
    feedback.classList.toggle('is-error', Boolean(isError));
    feedback.classList.remove('hidden');
  }

  function showResumesFeedback(message, isError) {
    const feedback = $('resumes-feedback');
    if (!feedback) return;
    feedback.textContent = String(message || '');
    feedback.classList.toggle('is-error', Boolean(isError));
    feedback.classList.remove('hidden');
  }

  function showPrepFeedback(message, isError) {
    const feedback = $('prep-feedback');
    if (!feedback) return;
    feedback.textContent = String(message || '');
    feedback.classList.toggle('is-error', Boolean(isError));
    feedback.classList.remove('hidden');
  }

  function showAppEditFeedback(message, isError) {
    const feedback = $('app-edit-feedback');
    if (!feedback) return;
    feedback.textContent = String(message || '');
    feedback.classList.toggle('is-error', Boolean(isError));
    feedback.classList.remove('hidden');
  }

  function showPracticeFeedback(message, isError) {
    const feedback = $('practice-feedback');
    if (!feedback) return;
    feedback.textContent = String(message || '');
    feedback.classList.toggle('is-error', Boolean(isError));
    feedback.classList.remove('hidden');
  }

  function formatPracticeTimer(totalSeconds) {
    const secs = Math.max(0, Math.floor(Number(totalSeconds) || 0));
    const hrs = Math.floor(secs / 3600);
    const mins = Math.floor((secs % 3600) / 60);
    const rem = secs % 60;
    const pad = (n) => String(n).padStart(2, '0');
    return hrs > 0 ? `${pad(hrs)}:${pad(mins)}:${pad(rem)}` : `${pad(mins)}:${pad(rem)}`;
  }

  function updatePracticeTimerUi() {
    const disp = $('practice-timer-display');
    const toggleBtn = $('practice-timer-toggle');
    if (disp) disp.textContent = formatPracticeTimer(state.practiceTimerSeconds);
    if (toggleBtn) toggleBtn.textContent = state.practiceTimerInterval ? 'Pause' : 'Start';
  }

  function togglePracticeTimer() {
    if (state.practiceTimerInterval) {
      clearInterval(state.practiceTimerInterval);
      state.practiceTimerInterval = null;
    } else {
      state.practiceTimerInterval = setInterval(() => {
        state.practiceTimerSeconds += 1;
        updatePracticeTimerUi();
      }, 1000);
    }
    updatePracticeTimerUi();
  }

  function resetPracticeTimer() {
    if (state.practiceTimerInterval) {
      clearInterval(state.practiceTimerInterval);
      state.practiceTimerInterval = null;
    }
    state.practiceTimerSeconds = 0;
    updatePracticeTimerUi();
  }

  function getPracticeStarterCode(problem, lang) {
    if (!problem || typeof problem !== 'object') return '';
    if (lang === 'rust') return problem.starter_code_rust || '';
    if (lang === 'cpp') return problem.starter_code_cpp || '';
    return problem.starter_code_python || '';
  }

  function practiceDraftKey(problemId, lang) {
    return `${problemId || ''}::${lang || 'python'}`;
  }

  async function fetchPracticeProblems(keepSelection) {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/practice/problems', { cache: 'no-cache' });
      if (!resp.ok) return;
      const body = await resp.json();
      state.practiceProblems = Array.isArray(body.problems) ? body.problems : [];
      if (!keepSelection || !state.practiceProblems.some((p) => p && p.id === state.selectedPracticeId)) {
        state.selectedPracticeId = state.practiceProblems[0]?.id || '';
      }
      renderPracticeView();
      if (state.selectedPracticeId) {
        await fetchPracticeAttempts(state.selectedPracticeId);
      }
    } catch (_) {}
  }

  async function fetchPracticeAttempts(problemId) {
    if (state.mode !== 'local_live' || !problemId) {
      state.practiceAttempts = [];
      renderPracticeAttempts();
      return;
    }
    try {
      const resp = await fetch(`/api/practice/problems/${encodeURIComponent(problemId)}/attempts`, {
        cache: 'no-cache',
      });
      if (!resp.ok) {
        state.practiceAttempts = [];
        renderPracticeAttempts();
        return;
      }
      const body = await resp.json();
      if (state.selectedPracticeId === problemId) {
        state.practiceAttempts = Array.isArray(body.attempts) ? body.attempts : [];
        renderPracticeAttempts();
      }
    } catch (_) {
      state.practiceAttempts = [];
      renderPracticeAttempts();
    }
  }

  function appendPracticeCaseRow(defaults) {
    const container = $('practice-new-cases');
    if (!container) return;
    const idx = container.children.length + 1;
    const row = createEl('div', 'practice-case-row');

    const labelInput = createEl('input', 'search-input discover-input');
    labelInput.type = 'text';
    labelInput.placeholder = `Case ${idx}`;
    labelInput.value = defaults?.label || `Case ${idx}`;
    labelInput.setAttribute('aria-label', 'Test case label');
    labelInput.setAttribute('data-case-field', 'label');

    const inArea = createEl('textarea', 'practice-case-textarea');
    inArea.rows = 2;
    inArea.placeholder = 'Stdin input…';
    inArea.value = defaults?.input || '';
    inArea.setAttribute('aria-label', 'Test case input');
    inArea.setAttribute('data-case-field', 'input');

    const outArea = createEl('textarea', 'practice-case-textarea');
    outArea.rows = 2;
    outArea.placeholder = 'Expected stdout…';
    outArea.value = defaults?.expected_output || '';
    outArea.setAttribute('aria-label', 'Test case expected output');
    outArea.setAttribute('data-case-field', 'expected_output');

    const rmBtn = createEl('button', 'btn btn-sm btn-ghost', 'Remove');
    rmBtn.type = 'button';
    rmBtn.addEventListener('click', () => {
      if (container.children.length > 1) {
        row.remove();
      }
    });

    row.appendChild(labelInput);
    row.appendChild(inArea);
    row.appendChild(outArea);
    row.appendChild(rmBtn);
    container.appendChild(row);
  }

  function resetPracticeCreateForm() {
    const form = $('practice-create-form');
    if (form) form.reset();
    const casesEl = $('practice-new-cases');
    if (casesEl) {
      casesEl.replaceChildren();
      appendPracticeCaseRow({ label: 'Case 1', input: '', expected_output: '' });
    }
  }

  async function submitCustomPracticeProblem() {
    if (state.mode !== 'local_live') return;
    const title = ($('practice-new-title')?.value || '').trim();
    const difficulty = ($('practice-new-difficulty')?.value || 'medium').trim().toLowerCase();
    const category = ($('practice-new-category')?.value || '').trim() || 'custom';
    const promptMd = ($('practice-new-prompt')?.value || '').trim();
    const constraints = ($('practice-new-constraints')?.value || '').trim();
    const hintsRaw = ($('practice-new-hints')?.value || '').split('\n').map((s) => s.trim()).filter(Boolean);
    const submitBtn = $('practice-new-submit');

    const testCases = [];
    const casesEl = $('practice-new-cases');
    if (casesEl) {
      Array.from(casesEl.querySelectorAll('.practice-case-row')).forEach((row, i) => {
        const label = (row.querySelector('[data-case-field="label"]')?.value || '').trim() || `Case ${i + 1}`;
        const input = row.querySelector('[data-case-field="input"]')?.value ?? '';
        const expected = (row.querySelector('[data-case-field="expected_output"]')?.value ?? '').trim();
        if (expected || input.trim()) {
          testCases.push({ label, input, expected_output: expected });
        }
      });
    }

    if (!title) {
      showPracticeFeedback('Custom problem title is required.', true);
      $('practice-new-title')?.focus();
      return;
    }
    if (!promptMd) {
      showPracticeFeedback('Problem statement is required.', true);
      $('practice-new-prompt')?.focus();
      return;
    }
    if (!testCases.length || testCases.some((tc) => !tc.expected_output)) {
      showPracticeFeedback('Provide at least 1 test case with a non-empty expected output.', true);
      return;
    }

    if (submitBtn) {
      submitBtn.disabled = true;
      submitBtn.textContent = 'Saving…';
    }

    try {
      const payload = {
        title,
        difficulty,
        category,
        prompt_md: promptMd,
        constraints,
        hints: hintsRaw,
        test_cases: testCases,
      };
      const resp = await fetch('/api/practice/problems', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      const created = body.problem;
      if (created && created.id) {
        state.practiceProblems = [
          created,
          ...state.practiceProblems.filter((p) => p && p.id !== created.id),
        ];
        state.selectedPracticeId = created.id;
        state.practiceFilter = 'all';
        state.practiceHintsOpen = false;
        state.practiceLastRun = null;
      }

      resetPracticeCreateForm();
      $('practice-create-panel')?.classList.add('hidden');
      showPracticeFeedback(`Saved custom problem "${created?.title || title}" to Practice Lab.`, false);
      renderPracticeView();
      if (state.selectedPracticeId) {
        await fetchPracticeAttempts(state.selectedPracticeId);
      }
    } catch (err) {
      showPracticeFeedback(`Failed to save custom problem: ${err.message || err}`, true);
    } finally {
      if (submitBtn) {
        submitBtn.disabled = false;
        submitBtn.textContent = 'Save Problem to Lab';
      }
    }
  }

  async function runPracticeSolution() {
    if (state.mode !== 'local_live') return;
    const problemId = state.selectedPracticeId;
    if (!problemId) {
      showPracticeFeedback('Select a practice problem first.', true);
      return;
    }

    const lang = ($('practice-lang')?.value || state.practiceLang || 'python').trim();
    const code = $('practice-code')?.value || '';
    const notes = ($('practice-run-notes')?.value || '').trim();
    const runBtn = $('practice-run-btn');

    if (!code.trim()) {
      showPracticeFeedback('Write or paste code in the editor before running tests.', true);
      $('practice-code')?.focus();
      return;
    }

    if (runBtn) {
      runBtn.disabled = true;
      runBtn.textContent = 'Running Tests…';
    }

    try {
      const payload = { language: lang, code };
      if (notes) payload.notes = notes;
      const resp = await fetch(`/api/practice/problems/${encodeURIComponent(problemId)}/run`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      state.practiceLastRun = { problemId, response: body };
      renderPracticeResults();
      const resBox = $('practice-results');
      if (resBox && !resBox.classList.contains('hidden')) {
        resBox.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
      }
      if (body.all_passed) {
        showPracticeFeedback(
          `ALL PASSED (${body.passed}/${body.total} tests in ${body.runtime_ms ?? 0} ms)!`,
          false
        );
      } else {
        showPracticeFeedback(
          `${body.passed ?? 0} / ${body.total ?? 0} tests passed (${body.runtime_ms ?? 0} ms). Inspect diffs below.`,
          true
        );
      }
      await fetchPracticeProblems(true);
    } catch (err) {
      showPracticeFeedback(`Test runner error: ${err.message || err}`, true);
    } finally {
      if (runBtn) {
        runBtn.disabled = false;
        runBtn.textContent = 'Run Tests Locally';
      }
    }
  }

  const ALLOWED_SCREENSHOT_MIMES = new Set(['image/png', 'image/jpeg', 'image/webp']);
  const MAX_SCREENSHOT_BYTES = 8 * 1024 * 1024;

  function clearPracticeScreenshot() {
    state.practiceScreenshot = null;
    const input = $('practice-screenshot-input');
    if (input) input.value = '';
    const preview = $('practice-screenshot-preview');
    if (preview) preview.classList.add('hidden');
    const thumb = $('practice-screenshot-thumb');
    if (thumb) thumb.removeAttribute('src');
    const clearBtn = $('practice-screenshot-clear-btn');
    if (clearBtn) clearBtn.classList.add('hidden');
  }

  function setPracticeScreenshotOpen(open) {
    state.practiceScreenshotOpen = Boolean(open);
    const sec = $('practice-screenshot-section');
    const body = $('practice-screenshot-body');
    const toggle = $('practice-screenshot-toggle');
    if (sec) sec.classList.toggle('is-collapsed', !state.practiceScreenshotOpen);
    if (body) body.classList.toggle('hidden', !state.practiceScreenshotOpen);
    if (toggle) toggle.setAttribute('aria-expanded', state.practiceScreenshotOpen ? 'true' : 'false');
  }

  function handlePracticeScreenshotFile(file) {
    if (!file) return;
    setPracticeScreenshotOpen(true);
    const mime = String(file.type || '').toLowerCase();
    if (!ALLOWED_SCREENSHOT_MIMES.has(mime)) {
      showPracticeFeedback('Unsupported image type. Use PNG, JPEG, or WebP screenshots.', true);
      return;
    }
    if (file.size > MAX_SCREENSHOT_BYTES) {
      showPracticeFeedback('Screenshot exceeds the 8 MiB limit. Crop or compress the image first.', true);
      return;
    }

    const reader = new FileReader();
    reader.onload = () => {
      const dataUrl = typeof reader.result === 'string' ? reader.result : '';
      const prefixMatch = dataUrl.match(/^data:(image\/(?:png|jpeg|webp));base64,(.+)$/i);
      if (!prefixMatch) {
        showPracticeFeedback('Failed to encode screenshot as a valid base64 PNG/JPEG/WebP data URL.', true);
        return;
      }
      state.practiceScreenshot = {
        mimeType: prefixMatch[1].toLowerCase(),
        base64: prefixMatch[2],
        dataUrl,
        name: file.name || 'clipboard-screenshot.png',
        sizeBytes: file.size,
      };
      const thumb = $('practice-screenshot-thumb');
      const meta = $('practice-screenshot-meta');
      const preview = $('practice-screenshot-preview');
      const clearBtn = $('practice-screenshot-clear-btn');
      if (thumb) thumb.src = dataUrl;
      if (meta) {
        const kb = Math.max(1, Math.round(file.size / 1024));
        meta.textContent = `${state.practiceScreenshot.name} (${kb} KiB · ${state.practiceScreenshot.mimeType})`;
      }
      if (preview) preview.classList.remove('hidden');
      if (clearBtn) clearBtn.classList.remove('hidden');
      showPracticeFeedback('Screenshot loaded locally. Click "Analyze & Explain Solution" to generate concise reasoning.', false);
    };
    reader.onerror = () => {
      showPracticeFeedback('Unable to read image file locally.', true);
    };
    reader.readAsDataURL(file);
  }

  async function analyzePracticeScreenshot() {
    if (state.mode !== 'local_live') return;
    const textVal = ($('practice-screenshot-text')?.value || '').trim();
    const shot = state.practiceScreenshot;
    const btn = $('practice-solve-btn');

    if (!shot && !textVal) {
      showPracticeFeedback('Paste or choose a screenshot, or enter problem text before analyzing.', true);
      $('practice-screenshot-text')?.focus();
      return;
    }

    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Analyzing…';
    }

    try {
      const payload = {
        language: $('practice-lang')?.value || state.practiceLang || 'python',
      };
      if (shot) {
        payload.image_base64 = shot.base64;
        payload.mime_type = shot.mimeType;
      }
      if (textVal) payload.problem_text = textVal;

      const resp = await fetch('/api/practice/solve-screenshot', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      state.practiceSolution = body;
      renderPracticeSolution();
      showPracticeFeedback(
        body.mode === 'unconfigured'
          ? (body.note || 'Screenshot solver requires GEMINI_API_KEY in live mode.')
          : `Analyzed "${body.title || 'Problem'}" (${body.mode || 'ready'}).`,
        body.mode === 'unconfigured'
      );
    } catch (err) {
      showPracticeFeedback(`Screenshot analysis failed: ${err.message || err}`, true);
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Analyze & Explain Solution';
      }
    }
  }

  async function saveSolvedAsPracticeProblem(sol, btn) {
    if (state.mode !== 'local_live' || !sol) return;
    const title = String(sol.title || '').trim() || 'Imported Practice Problem';
    const difficulty = ['easy', 'medium', 'hard'].includes(String(sol.difficulty || '').toLowerCase())
      ? String(sol.difficulty).toLowerCase()
      : 'medium';
    const category = String(sol.category || 'custom').trim() || 'custom';
    const promptMd = String(sol.problem_summary || title).trim();
    const hints = Array.isArray(sol.reasoning_steps)
      ? sol.reasoning_steps.map((s) => String(s || '').trim()).filter(Boolean)
      : [];
    const suggested = Array.isArray(sol.suggested_test_cases)
      ? sol.suggested_test_cases
          .filter((tc) => tc && String(tc.expected_output || '').trim())
          .map((tc, i) => ({
            label: String(tc.label || `Sample ${i + 1}`),
            input: String(tc.input ?? ''),
            expected_output: String(tc.expected_output ?? '').trim(),
          }))
      : [];
    const testCases = suggested.length
      ? suggested
      : [{ label: 'Sample 1', input: '1\n', expected_output: '1' }];

    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Saving…';
    }

    try {
      const resp = await fetch('/api/practice/problems', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          title,
          difficulty,
          category,
          prompt_md: promptMd,
          constraints: '',
          hints,
          test_cases: testCases,
        }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      const created = body.problem;
      if (created && created.id) {
        state.practiceProblems = [
          created,
          ...state.practiceProblems.filter((p) => p && p.id !== created.id),
        ];
        state.selectedPracticeId = created.id;
        state.practiceFilter = 'all';
        state.practiceLastRun = null;
      }
      showPracticeFeedback(`Saved "${created?.title || title}" into your permanent Practice Lab bank.`, false);
      renderPracticeView();
      if (state.selectedPracticeId) {
        await fetchPracticeAttempts(state.selectedPracticeId);
      }
    } catch (err) {
      showPracticeFeedback(`Save as Practice Problem failed: ${err.message || err}`, true);
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Save as Practice Problem';
      }
    }
  }

  function openAppEditor(app) {
    if (state.mode !== 'local_live' || !app || !app.id) return;
    state.editingAppId = app.id;
    const panel = $('app-editor-panel');
    const compEl = $('app-edit-company');
    const roleEl = $('app-edit-role');
    const reqEl = $('app-edit-reqid');
    const statusEl = $('app-edit-status');
    const notesEl = $('app-edit-notes');
    const feedbackEl = $('app-edit-feedback');

    if (compEl) compEl.textContent = app.company || 'Company';
    if (roleEl) roleEl.textContent = app.role || '—';
    if (reqEl) {
      if (app.reqId) {
        reqEl.textContent = app.reqId;
        reqEl.classList.remove('hidden');
      } else {
        reqEl.textContent = '';
        reqEl.classList.add('hidden');
      }
    }
    if (statusEl) {
      const validValues = new Set(Array.from(statusEl.options).map((o) => o.value));
      statusEl.value = validValues.has(app.status) ? app.status : 'queued';
    }
    if (notesEl) notesEl.value = app.notes || '';
    if (feedbackEl) feedbackEl.classList.add('hidden');
    if (panel) {
      panel.classList.remove('hidden');
      panel.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    }
    renderLedger();
    if (statusEl) statusEl.focus();
  }

  function closeAppEditor() {
    state.editingAppId = '';
    const panel = $('app-editor-panel');
    if (panel) panel.classList.add('hidden');
    renderLedger();
  }

  async function saveApplicationEdit() {
    if (state.mode !== 'local_live' || !state.editingAppId) return;
    const statusEl = $('app-edit-status');
    const notesEl = $('app-edit-notes');
    const saveBtn = $('app-edit-save-btn');
    const appId = state.editingAppId;
    const status = statusEl ? statusEl.value.trim() : '';
    const notes = notesEl ? notesEl.value : '';

    if (!status) {
      showAppEditFeedback('Select a valid application status before saving.', true);
      return;
    }

    if (saveBtn) {
      saveBtn.disabled = true;
      saveBtn.textContent = 'Saving…';
    }

    try {
      const resp = await fetch(`/api/applications/${encodeURIComponent(appId)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ status, notes }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      const updatedApp = body.application || {};
      const labelCompany = updatedApp.company || updatedApp.company_name || $('app-edit-company')?.textContent || appId;
      const labelRole = updatedApp.role || $('app-edit-role')?.textContent || '';
      const stLabel = STATUS_META[status]?.label || status;

      state.editingAppId = '';
      const panel = $('app-editor-panel');
      if (panel) panel.classList.add('hidden');

      showAppEditFeedback(
        `Updated ${labelCompany}${labelRole ? ` — ${labelRole}` : ''} to ${stLabel}.`,
        false
      );
      await refreshLivePipelineData();
    } catch (err) {
      showAppEditFeedback(`Save failed: ${err.message || err}`, true);
    } finally {
      if (saveBtn) {
        saveBtn.disabled = false;
        saveBtn.textContent = 'Save Changes';
      }
    }
  }

  function isContractB2B(app) {
    return Boolean(app && app.kind && app.kind.kind === 'contract_b2b');
  }

  // --- Tooltip -------------------------------------------------------------
  const tooltipEl = $('tooltip');

  function showTooltip(ev, html) {
    if (!tooltipEl) return;
    tooltipEl.innerHTML = html;
    tooltipEl.classList.remove('hidden');
    moveTooltip(ev);
  }

  function moveTooltip(ev) {
    if (!tooltipEl || tooltipEl.classList.contains('hidden')) return;
    const rect = tooltipEl.getBoundingClientRect();
    let x = ev.clientX + 12;
    let y = ev.clientY + 12;
    if (x + rect.width > window.innerWidth - 8) x = Math.max(8, ev.clientX - rect.width - 12);
    if (y + rect.height > window.innerHeight - 8) y = Math.max(8, ev.clientY - rect.height - 12);
    tooltipEl.style.left = `${x}px`;
    tooltipEl.style.top = `${y}px`;
  }

  function hideTooltip() {
    if (tooltipEl) tooltipEl.classList.add('hidden');
  }

  function bindTooltip(el, getHtml) {
    el.addEventListener('mouseenter', (e) => showTooltip(e, getHtml()));
    el.addEventListener('mousemove', moveTooltip);
    el.addEventListener('mouseleave', hideTooltip);
  }

  // --- Stats Computation (Resilient Fallback) ------------------------------
  const CAMPAIGN_DAY_FORMAT = new Intl.DateTimeFormat('en-CA', {
    timeZone: 'America/Phoenix',
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
  });

  function campaignToday() {
    return CAMPAIGN_DAY_FORMAT.format(new Date());
  }

  function computeStats(apps, meta, pre) {
    const dailyGoal = Number(pre?.totals?.dailyGoal || meta.dailyGoal || 100);
    const statusCounts = {
      offer: 0,
      interview: 0,
      submitted: 0,
      ready_to_submit: 0,
      action_needed: 0,
      already_applied_prior: 0,
      queued: 0,
      declined: 0,
      closed: 0,
      withdrawn: 0,
    };

    const allCompanies = new Set();
    const submittedCompanies = new Set();
    const dateMap = new Map();
    const compMap = new Map();
    const trackMap = new Map();
    const atsMap = new Map();
    let fullTimeTotal = 0;
    let contractB2BTotal = 0;

    for (const app of apps) {
      const st = STATUS_META[app.status] ? app.status : 'queued';
      statusCounts[st] += 1;

      if (isContractB2B(app)) contractB2BTotal += 1;
      else fullTimeTotal += 1;

      const isActiveSub = st === 'submitted' || st === 'interview' || st === 'offer';
      // A posting closed before submission was never an application, so only submitted closures count.
      const isCampaignDec =
        ((st === 'declined' && app.submittedVia !== 'prior') ||
          (st === 'closed' && CAMPAIGN_SUBMITTED_VIA.has(app.submittedVia))) &&
        Boolean(app.appliedDate);
      const company = app.company || 'Unknown';
      allCompanies.add(company);
      if (isActiveSub) submittedCompanies.add(company);

      if ((isActiveSub || isCampaignDec) && app.appliedDate) {
        dateMap.set(app.appliedDate, (dateMap.get(app.appliedDate) || 0) + 1);
      }

      if (!compMap.has(company)) {
        compMap.set(company, { company, interview: 0, submitted: 0, prior: 0, readyAction: 0, queued: 0, total: 0 });
      }
      const c = compMap.get(company);
      c.total += 1;
      if (st === 'interview' || st === 'offer') c.interview += 1;
      else if (st === 'submitted') c.submitted += 1;
      else if (st === 'already_applied_prior') c.prior += 1;
      else if (st === 'ready_to_submit' || st === 'action_needed') c.readyAction += 1;
      else if (st === 'queued') c.queued += 1;

      const track = app.track || 'Other';
      if (!trackMap.has(track)) trackMap.set(track, { track, submitted: 0, total: 0 });
      const t = trackMap.get(track);
      t.total += 1;
      if (isActiveSub) t.submitted += 1;

      const ats = app.ats || 'Custom';
      if (!atsMap.has(ats)) {
        atsMap.set(ats, { ats, autoSubmitted: 0, oneClickUser: 0, manualQueued: 0, total: 0 });
      }
      const a = atsMap.get(ats);
      a.total += 1;
      if (isActiveSub && app.submittedVia === 'agent_auto') a.autoSubmitted += 1;
      else if (isActiveSub || st === 'ready_to_submit') a.oneClickUser += 1;
      else a.manualQueued += 1;
    }

    const dates = Array.from(dateMap.keys()).sort();
    let cum = 0;
    const computedByDate = dates.map((date) => {
      const submitted = dateMap.get(date) || 0;
      cum += submitted;
      return { date, submitted, cumulative: cum };
    });

    const todayDate = pre?.totals?.todayDate || campaignToday();

    const totals = {
      all: apps.length,
      offers: statusCounts.offer,
      interviews: statusCounts.interview,
      submitted: statusCounts.submitted + statusCounts.interview + statusCounts.offer,
      submittedCampaign: cum || statusCounts.submitted + statusCounts.interview,
      submittedToday: dateMap.get(todayDate) || 0,
      readyToSubmit: statusCounts.ready_to_submit,
      actionNeeded: statusCounts.action_needed,
      alreadyAppliedPrior: statusCounts.already_applied_prior,
      queued: statusCounts.queued,
      declined: statusCounts.declined,
      closed: statusCounts.closed,
      uniqueCompaniesTotal: allCompanies.size,
      uniqueCompaniesSubmitted: submittedCompanies.size,
      dailyGoal,
      todayDate,
      ...(pre?.totals || {}),
    };

    const byKind = pre?.byKind || {
      fullTimeTotal,
      contractB2bTotal: contractB2BTotal,
    };

    const byDate = Array.isArray(pre?.byDate) && pre.byDate.length ? pre.byDate : computedByDate;
    const byCompany = Array.from(compMap.values()).sort((a, b) => b.total - a.total || a.company.localeCompare(b.company));
    const byTrack = Array.from(trackMap.values()).sort((a, b) => b.total - a.total || a.track.localeCompare(b.track));
    const byAts = Array.from(atsMap.values()).sort((a, b) => b.total - a.total || a.ats.localeCompare(b.ats));

    return { totals, byKind, byDate, byCompany, byTrack, byAts, statusCounts };
  }

  // JS fallback for `DashboardCharts` (used only when the Rust WASM engine is unavailable).
  function computeChartsFallback(stats) {
    const t = stats.totals;
    const k = stats.byKind;
    const dailyGoal = Math.max(1, Number(t.dailyGoal || 100));
    const submitted = Number(t.submittedCampaign ?? t.submitted ?? 0);
    const readyToSubmit = Number(t.readyToSubmit || 0);
    const actionNeeded = Number(t.actionNeeded || 0);
    const pct = (part, whole) => Math.round((part / Math.max(1, whole)) * 100);
    const days = stats.byDate || [];
    const maxDaily = Math.max(dailyGoal, ...days.map((d) => d.submitted));
    const maxCumulative = Math.max(1, ...days.map((d) => d.cumulative));
    const funnelValues = [
      ['queued', Number(t.queued || 0)],
      ['ready', readyToSubmit + actionNeeded],
      ['submitted', Number(t.submitted || 0)],
      ['interview', Number(t.interviews || 0)],
      ['offer', Number(t.offers || 0)],
    ];
    const funnelMax = Math.max(1, ...funnelValues.map(([, v]) => v));
    const stacked = (rows) => {
      const scale = Math.max(1, ...rows.map((r) => r.total));
      return rows.map((r) => ({
        label: r.label,
        total: r.total,
        segments: r.values.map((value) => ({ value, fraction: value / scale })),
      }));
    };
    return {
      kpis: {
        submitted,
        pipelinePct: pct(submitted, t.all - (t.declined || 0) - (t.closed || 0)),
        uniqueCompaniesSubmitted: Number(t.uniqueCompaniesSubmitted || 0),
        uniqueCompaniesTotal: Number(t.uniqueCompaniesTotal || 0),
        interviews: Number(t.interviews || 0),
        todayDate: t.todayDate || '',
        submittedToday: Number(t.submittedToday || 0),
        dailyGoal,
        goalPct: Math.min(100, pct(Number(t.submittedToday || 0), dailyGoal)),
        goalRemaining: Math.max(0, dailyGoal - Number(t.submittedToday || 0)),
        readyToSubmit,
        actionNeeded,
        fullTime: Number(k.fullTimeTotal ?? t.all),
        contractB2b: Number(k.contractB2bTotal ?? 0),
        queued: Number(t.queued || 0),
      },
      velocity: {
        goalFraction: dailyGoal / maxDaily,
        days: days.map((d) => ({
          ...d,
          barFraction: d.submitted / maxDaily,
          cumulativeFraction: d.cumulative / maxCumulative,
        })),
      },
      funnel: funnelValues.map(([stage, value]) => ({ stage, value, fraction: value / funnelMax })),
      tracks: stacked(stats.byTrack.map((r) => ({ label: r.track, total: r.total, values: [r.submitted, Math.max(0, r.total - r.submitted)] }))),
      ats: stacked(stats.byAts.map((r) => ({ label: r.ats, total: r.total, values: [r.autoSubmitted, r.oneClickUser, r.manualQueued] }))),
      companies: stacked(stats.byCompany.slice(0, 15).map((r) => ({
        label: r.company,
        total: r.total,
        values: [r.interview, r.submitted, r.prior, r.readyAction, r.queued],
      }))),
    };
  }

  // --- Data & Vault Loading ------------------------------------------------
  async function probeLocalLiveApi() {
    const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
    const timer = controller ? setTimeout(() => controller.abort(), 1200) : null;
    try {
      const resp = await fetch('/api/health', {
        cache: 'no-cache',
        signal: controller ? controller.signal : undefined,
      });
      if (!resp.ok) return false;
      const body = await resp.json();
      return Boolean(body && body.ok === true && body.mode === 'local_live');
    } catch (_) {
      return false;
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  async function fetchLivePrepPacks(applications) {
    try {
      const resp = await fetch('/api/prep', { cache: 'no-cache' });
      if (resp.ok) {
        const data = await resp.json();
        const rawList = Array.isArray(data.prep_packs) ? data.prep_packs : [];
        const appById = new Map((applications || []).filter((a) => a && a.id).map((a) => [a.id, a]));
        return rawList.map((item) => {
          const pk = item.pack || item;
          const oppId = item.opportunity_id || pk.opportunity_id || pk.opportunityId || '';
          const matchedOpp = appById.get(oppId) || item.opportunity || {
            id: oppId,
            company: item.company || pk.company_slug || '',
            role: item.role || '',
            resume: item.resume || pk.resume_artifact || '',
            track: item.track || '',
          };
          return {
            opportunity_id: oppId,
            opportunity: matchedOpp,
            pack: pk,
            markdown: item.markdown || '',
            generated_at: item.generated_at || '',
          };
        });
      }
    } catch (_) {}
    return [];
  }

  async function ensureLiveVaultEnvelopeLoaded() {
    if (state.vaultEnvelopeChecked) return;
    state.vaultEnvelopeChecked = true;
    try {
      const resp = await fetch('./data/encrypted-vault.json', { cache: 'no-cache' });
      if (resp.ok) {
        state.vaultEnvelope = await resp.json();
        updateVaultAvailabilityUi();
      }
    } catch (_) {}
  }

  async function fetchLiveResumes() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/resumes', { cache: 'no-cache' });
      if (!resp.ok) return;
      const body = await resp.json();
      state.liveResumes = Array.isArray(body.resumes) ? body.resumes : [];
      state.liveResumesMode = body.mode || (state.demoInfo?.demo ? 'demo' : 'live');
      renderResumesView();
    } catch (_) {}
  }

  function bindResumeStudio() {
    const source = $('studio-latex');
    const jd = $('studio-jd');
    const status = $('studio-status');
    const preview = $('studio-pdf');
    const open = $('studio-open');
    const compile = $('studio-compile');
    const tailor = $('studio-tailor');
    function invalidate() {
      preview.classList.add('hidden');
      preview.removeAttribute('src');
      open.classList.add('hidden');
      open.removeAttribute('href');
      status.textContent = 'Compile to preview this draft.';
    }
    source.addEventListener('input', invalidate);
    $('studio-file').addEventListener('change', async (event) => {
      const file = event.target.files[0];
      if (!file) return;
      try {
        source.value = await file.text();
        invalidate();
      } catch (err) {
        status.textContent = err.message;
      }
    });
    async function run(action) {
      if (state.mode !== 'local_live' || state.demoInfo?.demo) return;
      const latex = source.value;
      const description = jd.value;
      const matching = action === 'tailor';
      if (matching && !description.trim()) {
        status.textContent = 'Enter a job description first.';
        jd.focus();
        return;
      }
      invalidate();
      compile.disabled = tailor.disabled = true;
      status.textContent = matching ? 'Matching existing bullets…' : 'Compiling and checking the PDF…';
      try {
        const resp = await fetch(`/api/resumes/${action}`, {
          method: 'POST', headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(matching ? { latex, jd: description } : { latex }),
        });
        const result = await resp.json();
        if (!resp.ok) throw new Error(result.error || 'Could not process this draft.');
        if (source.value !== latex || (matching && jd.value !== description)) {
          invalidate();
          return;
        }
        if (matching) {
          source.value = result.latex;
          status.textContent = result.matches.length
            ? `Matched ${result.matches.join(', ')}. Review the order and compile.`
            : 'No matches. Use one line per item in an itemize list.';
          return;
        }
        const url = `/api/resumes/pdf/${encodeURIComponent(result.filename)}`;
        preview.src = open.href = url;
        preview.classList.remove('hidden');
        open.classList.remove('hidden');
        status.textContent = `Passed the one-page gate. SHA-256 ${result.sha256}`;
        await fetchLiveResumes();
      } catch (err) {
        status.textContent = err.message;
      } finally {
        compile.disabled = tailor.disabled = false;
      }
    }
    compile.addEventListener('click', () => run('compile'));
    tailor.addEventListener('click', () => run('tailor'));
  }

  async function verifyResumeGate(resume, btn) {
    if (state.mode !== 'local_live' || !resume || !resume.filename) return;
    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Verifying…';
    }

    try {
      const resp = await fetch('/api/resumes/verify', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ filename: resume.filename }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      const idx = state.liveResumes.findIndex((r) => r && r.filename === resume.filename);
      const updated = {
        ...resume,
        filename: body.filename || resume.filename,
        page_count: body.page_count ?? resume.page_count,
        page_size: body.page_size || resume.page_size || '',
        sha256: body.sha256 || resume.sha256 || '',
        status: body.status || resume.status || 'fail',
        defects: Array.isArray(body.defects) ? body.defects : [],
      };
      if (idx >= 0) {
        state.liveResumes[idx] = updated;
      } else {
        state.liveResumes.push(updated);
      }

      const isPass = String(updated.status).toLowerCase() === 'pass';
      const shortSha = updated.sha256 ? String(updated.sha256).slice(0, 12) : 'n/a';
      if (isPass) {
        showResumesFeedback(
          `PASS: ${updated.filename} (${updated.page_count ?? 1} / 1 page, sha256 ${shortSha}) cleared the 1-page hard gate.`,
          false
        );
      } else {
        const defectText = updated.defects.length ? updated.defects.join('; ') : 'exceeds 1-page hard gate';
        showResumesFeedback(
          `BLOCKED: ${updated.filename} (${updated.page_count ?? '?'} pages) — ${defectText}.`,
          true
        );
      }
      renderResumesView();
    } catch (err) {
      showResumesFeedback(`Resume verification failed: ${err.message || err}`, true);
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Re-Verify Gate';
      }
    }
  }

  async function generatePrepPack() {
    if (state.mode !== 'local_live') {
      showPrepFeedback('Live prep pack generation requires `hunt serve` or `hunt demo` locally.', true);
      return;
    }
    const select = $('prep-opportunity-select');
    const btn = $('prep-generate-btn');
    const oppId = select ? select.value.trim() : '';
    if (!oppId) {
      showPrepFeedback('Select an opportunity before generating a prep pack.', true);
      return;
    }

    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Generating…';
    }

    try {
      const resp = await fetch('/api/prep/generate', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ opportunity_id: oppId }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      const resolvedId = body.opportunity_id || oppId;
      const existingOpp = state.applications.find((a) => a && a.id === resolvedId) || {};
      const entry = {
        opportunity_id: resolvedId,
        opportunity: {
          ...existingOpp,
          id: resolvedId,
          company: body.company || existingOpp.company || '',
          role: body.role || existingOpp.role || '',
          resume: body.resume || existingOpp.resume || '',
          track: body.track || existingOpp.track || '',
        },
        pack: body.pack || {},
        markdown: body.markdown || '',
        generated_at: body.generated_at || '',
      };

      state.livePrepPacks = [
        entry,
        ...state.livePrepPacks.filter((p) => {
          const pid = p?.opportunity_id || p?.opportunity?.id || p?.pack?.opportunity_id || p?.pack?.opportunityId || '';
          return pid !== resolvedId;
        }),
      ];
      state.selectedPrepOpportunityId = resolvedId;

      const labelCompany = entry.opportunity.company || resolvedId;
      const labelRole = entry.opportunity.role || '';
      const labelResume = entry.opportunity.resume || entry.pack?.resume_artifact || entry.pack?.resumeArtifact || '';
      showPrepFeedback(
        `Generated fact-checked prep pack for ${labelCompany}${labelRole ? ` — ${labelRole}` : ''}${labelResume ? ` (bound to ${labelResume})` : ''}.`,
        false
      );
      renderPrepView();
    } catch (err) {
      showPrepFeedback(`Prep pack generation failed: ${err.message || err}`, true);
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Generate Fact-Checked Prep Pack';
      }
    }
  }

  function buildFallbackPrepMarkdown(entry) {
    if (entry && typeof entry.markdown === 'string' && entry.markdown.trim()) {
      return entry.markdown;
    }
    const pk = entry?.pack || entry || {};
    const opp = entry?.opportunity || {};
    const company = opp.company || pk.company_slug || pk.companySlug || 'Opportunity';
    const role = opp.role || pk.opportunity_id || pk.opportunityId || '';
    const resume = opp.resume || pk.resume_artifact || pk.resumeArtifact || 'Unassigned';
    const jd = pk.jd_summary || pk.jdSummary || '';
    const brief = pk.company_brief || pk.companyBrief || '';
    const topics = Array.isArray(pk.prep_topics || pk.prepTopics) ? pk.prep_topics || pk.prepTopics : [];

    const lines = [
      `# Interview Prep Pack — ${company}${role ? ` (${role})` : ''}`,
      '',
      `- **Resume Artifact:** \`${resume}\``,
    ];
    if (opp.track) lines.push(`- **Track:** ${opp.track}`);
    if (entry?.generated_at) lines.push(`- **Generated At:** ${entry.generated_at}`);
    if (jd) {
      lines.push('', '## Role Summary', '', jd);
    }
    if (brief) {
      lines.push('', '## Company Brief', '', brief);
    }
    if (topics.length) {
      lines.push('', '## Technical Prep Topics', '');
      for (const topic of topics) {
        lines.push(`- ${topic}`);
      }
    }
    lines.push('');
    return lines.join('\n');
  }

  function downloadPrepMarkdown(entry) {
    if (!entry) {
      showPrepFeedback('No prep pack available to export yet. Generate a prep pack first.', true);
      return;
    }
    const md = buildFallbackPrepMarkdown(entry);
    const pk = entry.pack || {};
    const opp = entry.opportunity || {};
    const rawSlug = opp.id || entry.opportunity_id || pk.opportunity_id || pk.opportunityId || opp.company || 'prep-pack';
    const safeSlug = String(rawSlug).toLowerCase().replace(/[^a-z0-9._-]+/g, '-').replace(/^-+|-+$/g, '') || 'prep-pack';
    const filename = `huntos-prep-${safeSlug}.md`;

    const blob = new Blob([md], { type: 'text/markdown;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = filename;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);

    showPrepFeedback(`Downloaded ${filename} (${md.length} bytes).`, false);
  }

  async function refreshLiveThreads() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/threads', { cache: 'no-cache' });
      if (!resp.ok) return;
      const threads = await resp.json();
      state.liveThreads = Array.isArray(threads) ? threads : [];
      renderThreadsView();
    } catch (_) {}
  }

  async function approveLiveDraft(threadId, messageId) {
    try {
      const resp = await fetch(`/api/threads/${encodeURIComponent(threadId)}/approve`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          message_id: messageId,
          approved_at: new Date().toISOString(),
        }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }
      showThreadsFeedback(
        `Draft approved for thread ${threadId} (staged for manual or gated dispatch; never auto-sent).`,
        false
      );
      await refreshLiveThreads();
    } catch (err) {
      showThreadsFeedback(`Approval failed: ${err.message || err}`, true);
    }
  }

  async function submitDraftReply() {
    if (state.mode !== 'local_live') return;
    const threadId = state.selectedThreadId;
    if (!threadId) {
      showThreadsFeedback('Select a recruiter thread before saving a reply draft.', true);
      return;
    }

    const bodyInput = $('draft-body');
    const subjectInput = $('draft-subject');
    const saveBtn = $('draft-save-btn');
    const body = bodyInput ? bodyInput.value.trim() : '';
    const subject = subjectInput ? subjectInput.value.trim() : '';

    if (!body) {
      showThreadsFeedback('Reply draft body cannot be empty.', true);
      if (bodyInput) bodyInput.focus();
      return;
    }

    if (saveBtn) {
      saveBtn.disabled = true;
      saveBtn.textContent = 'Saving Draft…';
    }

    try {
      const payload = { body };
      if (subject) payload.subject = subject;
      const resp = await fetch(`/api/threads/${encodeURIComponent(threadId)}/draft-reply`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const resBody = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(resBody.error || resBody.message || `HTTP ${resp.status}`);
      }

      if (bodyInput) bodyInput.value = '';
      if (subjectInput) subjectInput.value = '';
      const approvalState = resBody.approval_state || 'draft';
      showThreadsFeedback(
        `Draft saved to thread ${resBody.thread_id || threadId} (approval_state: ${approvalState} — requires explicit human approval, auto-send blocked).`,
        false
      );
      await refreshLiveThreads();
    } catch (err) {
      showThreadsFeedback(`Failed to save draft reply: ${err.message || err}`, true);
    } finally {
      if (saveBtn) {
        saveBtn.disabled = false;
        saveBtn.textContent = 'Save Draft (Never Auto-Sends)';
      }
    }
  }

  async function refreshLivePipelineData() {
    if (state.mode !== 'local_live') return;
    const [appsRes, statsRes, contractsRes] = await Promise.allSettled([
      fetch('/api/applications', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/stats', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/contracts', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
    ]);

    if (appsRes.status === 'fulfilled' && appsRes.value) {
      const ledger = appsRes.value;
      const preStats = statsRes.status === 'fulfilled' ? statsRes.value : null;
      state.meta = {
        campaignName: ledger.campaignName || preStats?.campaignName || state.meta.campaignName,
        updatedAt: ledger.updatedAt || preStats?.updatedAt || state.meta.updatedAt,
        dailyGoal: Number(ledger.dailyGoal || preStats?.totals?.dailyGoal || state.meta.dailyGoal || 100),
      };
      state.applications = Array.isArray(ledger.applications) ? ledger.applications : [];
      state.stats = computeDashboardStats(state.applications, state.meta, preStats);
      state.charts = computeDashboardCharts(state.stats);
    }
    if (contractsRes.status === 'fulfilled' && Array.isArray(contractsRes.value)) {
      state.liveContracts = contractsRes.value;
    }
    populatePrepOpportunitySelect();
    renderPrepStudio();
    renderHeaderAndKpis();
    renderCharts();
    renderLedger();
    renderContracts();
  }

  function setDiscoverStatus(message, variant) {
    const statusEl = $('discover-status');
    if (!statusEl) return;
    statusEl.textContent = String(message || '');
    statusEl.className = 'discover-status';
    if (variant === 'ok') statusEl.classList.add('is-ok');
    else if (variant === 'error') statusEl.classList.add('is-error');
    if (!message) statusEl.classList.add('hidden');
  }

  async function runAtsDiscovery() {
    if (state.mode !== 'local_live') return;
    const atsEl = $('discover-ats');
    const boardEl = $('discover-board');
    const queryEl = $('discover-query');
    const submitBtn = $('discover-submit');

    const ats = atsEl ? atsEl.value.trim() : 'greenhouse';
    const board = boardEl ? boardEl.value.trim() : '';
    const query = queryEl ? queryEl.value.trim() : '';

    if (!board) {
      const example = state.demoInfo?.demo ? 'helios-silicon' : 'anduril';
      setDiscoverStatus(`Enter a board slug (for example: ${example}) before scanning.`, 'error');
      if (boardEl) boardEl.focus();
      return;
    }

    if (submitBtn) {
      submitBtn.disabled = true;
      submitBtn.textContent = 'Scanning…';
    }
    setDiscoverStatus(`Scanning ${ats} board "${board}" and evaluating policy guards…`, '');

    try {
      const discoverPayload = { ats, board, limit: 20 };
      if (query) discoverPayload.query = query;
      const resp = await fetch('/api/discover', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(discoverPayload),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        throw new Error(body.error || body.message || `HTTP ${resp.status}`);
      }

      const results = Array.isArray(body.results) ? body.results : [];
      state.discoverResults = results;
      state.discoverMode = body.mode || (state.demoInfo?.demo ? 'demo' : 'live');

      const allowedCount = results.filter((r) => r && r.policy && r.policy.allowed === true).length;
      const guardedCount = results.length - allowedCount;
      setDiscoverStatus(
        `Scanned ${body.ats || ats} / ${body.board || board} (${state.discoverMode} mode): ${results.length} role(s) found — ${allowedCount} allowed, ${guardedCount} policy-guarded.`,
        'ok'
      );
      renderDiscoverView();
    } catch (err) {
      setDiscoverStatus(`Discovery scan failed: ${err.message || err}`, 'error');
    } finally {
      if (submitBtn) {
        submitBtn.disabled = false;
        submitBtn.textContent = 'Scan ATS Board';
      }
    }
  }

  async function queueDiscoveredRole(item, btn) {
    if (state.mode !== 'local_live' || !item) return;
    const key = discoverItemKey(item);
    if (btn) {
      btn.disabled = true;
      btn.textContent = 'Queueing…';
    }

    try {
      const queuePayload = {
        company: item.company || '',
        company_slug: item.company_slug || '',
        role: item.role || '',
        req_id: item.req_id || '',
        ats: item.ats || '',
        location: item.location || '',
        url: item.url || '',
        engagement_kind: item.engagement_kind || 'w2_full_time',
      };
      if (item.track) queuePayload.track = item.track;
      const resp = await fetch('/api/opportunities/queue', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(queuePayload),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        const errMsg = body.error || body.message || `HTTP ${resp.status}`;
        if (resp.status === 409 && body.decision) {
          item.policy = {
            allowed: false,
            decision: body.decision,
            reason: errMsg,
          };
          renderDiscoverResults();
        } else if (btn) {
          btn.disabled = false;
          btn.textContent = 'Queue Role';
        }
        setDiscoverStatus(`Queue blocked (${resp.status}): ${errMsg}`, 'error');
        return;
      }

      state.discoverQueuedKeys.add(key);
      if (btn) {
        btn.textContent = 'Queued ✓';
        btn.className = 'btn btn-sm btn-queued';
        btn.disabled = true;
      }
      setDiscoverStatus(
        `Queued ${body.company || item.company} — ${body.role || item.role} (${body.req_id || item.req_id || body.id || 'queued'}) into local SQLite ledger.`,
        'ok'
      );
      await refreshLivePipelineData();
    } catch (err) {
      if (btn) {
        btn.disabled = false;
        btn.textContent = 'Queue Role';
      }
      setDiscoverStatus(`Queue request failed: ${err.message || err}`, 'error');
    }
  }

  async function probeDemoInfo() {
    const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
    const timer = controller ? setTimeout(() => controller.abort(), 1200) : null;
    try {
      const resp = await fetch('/api/demo/info', {
        cache: 'no-cache',
        signal: controller ? controller.signal : undefined,
      });
      if (!resp.ok) return null;
      const body = await resp.json();
      const isDemo = Boolean(body && (body.demo_mode === true || body.demo === true));
      return isDemo ? { ...body, demo: true } : null;
    } catch (_) {
      return null;
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  function hasDemoQueryParam() {
    try {
      const params = new URLSearchParams(window.location.search);
      return params.get('demo') === '1' || params.get('demo') === 'true';
    } catch (_) {
      return false;
    }
  }

  function renderDemoBar() {
    const bar = $('demo-bar');
    if (!bar) return;
    if (!state.demoInfo || !state.demoInfo.demo) {
      bar.classList.add('hidden');
      return;
    }
    const pass = state.demoInfo.vaultPassphrase || 'huntos-demo-2026';
    $('demo-btn-vault').textContent = `4. Unlock Demo Vault (${pass})`;
    bar.classList.remove('hidden');
  }

  function showDemoResult(html, variant) {
    const box = $('demo-result');
    if (!box) return;
    box.className = `demo-result ${variant === 'blocked' ? 'is-blocked' : variant === 'ok' ? 'is-ok' : ''}`;
    box.innerHTML = html;
    box.classList.remove('hidden');
  }

  async function runDemoPolicyCheck(company, opportunity, label) {
    if (state.mode !== 'local_live') {
      showDemoResult(
        `<span>Static demo mode: run <code>./scripts/run-demo.sh</code> to execute live <code>GET /api/policy-check?company=${esc(company)}&amp;opportunity=${esc(opportunity)}</code> against Rust <code>hunt-domain</code>.</span>`,
        'ok'
      );
      return;
    }
    try {
      const url = `/api/policy-check?company=${encodeURIComponent(company)}&opportunity=${encodeURIComponent(opportunity)}`;
      const resp = await fetch(url, { cache: 'no-cache' });
      const data = await resp.json();
      if (data && data.allowed === false) {
        const detail = data.violation || 'Submission blocked by domain policy';
        showDemoResult(
          `<span><strong>BLOCKED (${esc(label)}):</strong> ${esc(detail)}</span><span class="chip">${esc(company)}</span>`,
          'blocked'
        );
      } else {
        showDemoResult(
          `<span><strong>ALLOW (${esc(label)}):</strong> ${esc(company)} / ${esc(opportunity)}</span>`,
          'ok'
        );
      }
    } catch (err) {
      showDemoResult(`<span>Policy check request failed: ${esc(err.message || err)}</span>`, 'blocked');
    }
  }

  async function runDemoVaultUnlock() {
    switchTab('vault');
    const pass = state.demoInfo?.vaultPassphrase || 'huntos-demo-2026';
    $('vault-passphrase').value = pass;

    if (!state.vaultEnvelope) {
      try {
        const resp = await fetch('./data/encrypted-vault.json', { cache: 'no-cache' });
        if (resp.ok) state.vaultEnvelope = await resp.json();
      } catch (_) {}
    }

    const errEl = $('vault-error');
    errEl.classList.add('hidden');
    try {
      const decrypted = await decryptVaultEnvelope(state.vaultEnvelope, pass);
      $('vault-passphrase').value = '';
      state.vaultUnlockedData = decrypted;
      updateVaultAvailabilityUi();
      const opps = (decrypted.opportunities || decrypted.applications || []).length;
      const threads = (decrypted.recruiter_threads || decrypted.recruiterThreads || decrypted.threads || []).length;
      const packs = (decrypted.interview_packs || decrypted.interviewPacks || []).length;
      showDemoResult(
        `<span><strong>WebCrypto AES-256-GCM Decrypted In-Browser:</strong> ${opps} opportunities, ${threads} recruiter threads, ${packs} interview prep packs (passphrase verified via PBKDF2-SHA256).</span>`,
        'ok'
      );
    } catch (err) {
      errEl.textContent = err.message || 'Demo vault decrypt failed.';
      errEl.classList.remove('hidden');
      showDemoResult(`<span>Vault unlock error: ${esc(err.message || err)}</span>`, 'blocked');
    }
  }

  async function loadLocalLiveData() {
    state.mode = 'local_live';
    const [appsRes, statsRes, contractsRes, threadsRes, resumesRes, answersRes, assessmentsRes, b2bRes, watchlistRes, applyRes, vaultStatusRes, prepStudioRes, practiceRes, swarmRes, demoRes] = await Promise.allSettled([
      fetch('/api/applications', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/stats', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/contracts', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/threads', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/resumes', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/answers', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/assessments', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/b2b-leads', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/watchlist', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/apply/runs', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/apply/vault-status', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/prep/modules', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/practice/problems', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('/api/swarm/status', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      probeDemoInfo(),
    ]);

    const ledger = appsRes.status === 'fulfilled' && appsRes.value ? appsRes.value : {};
    const preStats = statsRes.status === 'fulfilled' ? statsRes.value : null;
    state.liveContracts = contractsRes.status === 'fulfilled' && Array.isArray(contractsRes.value)
      ? contractsRes.value
      : null;
    state.liveThreads = threadsRes.status === 'fulfilled' && Array.isArray(threadsRes.value)
      ? threadsRes.value
      : [];
    if (resumesRes.status === 'fulfilled' && resumesRes.value) {
      state.liveResumes = Array.isArray(resumesRes.value.resumes) ? resumesRes.value.resumes : [];
      state.liveResumesMode = resumesRes.value.mode || '';
    } else {
      state.liveResumes = [];
      state.liveResumesMode = '';
    }
    if (answersRes.status === 'fulfilled' && answersRes.value && Array.isArray(answersRes.value.answers)) {
      state.candidateAnswers = answersRes.value.answers;
      state.candidateAnswersSummary = answersRes.value.summary || null;
    } else {
      state.candidateAnswers = [];
      state.candidateAnswersSummary = null;
    }
    if (assessmentsRes.status === 'fulfilled' && assessmentsRes.value && Array.isArray(assessmentsRes.value.assessments)) {
      state.assessments = assessmentsRes.value.assessments;
      state.assessmentsSummary = assessmentsRes.value.summary || null;
    } else {
      state.assessments = [];
      state.assessmentsSummary = null;
    }
    if (b2bRes.status === 'fulfilled' && b2bRes.value && Array.isArray(b2bRes.value.leads)) {
      state.b2bLeads = b2bRes.value.leads;
      state.b2bSummary = b2bRes.value.summary || null;
    } else {
      state.b2bLeads = [];
      state.b2bSummary = null;
    }
    if (watchlistRes.status === 'fulfilled' && watchlistRes.value) {
      state.watchlistCompanies = Array.isArray(watchlistRes.value.companies) ? watchlistRes.value.companies : [];
      state.watchlistPostings = Array.isArray(watchlistRes.value.postings) ? watchlistRes.value.postings : [];
      state.watchlistSummary = watchlistRes.value.summary || null;
      state.watchlistMode = watchlistRes.value.mode || '';
    } else {
      state.watchlistCompanies = [];
      state.watchlistPostings = [];
      state.watchlistSummary = null;
      state.watchlistMode = '';
    }
    if (applyRes.status === 'fulfilled' && applyRes.value) {
      state.applyRuns = Array.isArray(applyRes.value.runs) ? applyRes.value.runs : [];
      state.applyCapabilities = applyRes.value.capabilities || null;
    } else {
      state.applyRuns = [];
      state.applyCapabilities = null;
    }
    state.applyVaultStatus = vaultStatusRes.status === 'fulfilled' && vaultStatusRes.value
      ? vaultStatusRes.value
      : null;
    if (prepStudioRes.status === 'fulfilled' && prepStudioRes.value) {
      state.prepModules = Array.isArray(prepStudioRes.value.modules) ? prepStudioRes.value.modules : [];
      state.prepCitations = Array.isArray(prepStudioRes.value.citations) ? prepStudioRes.value.citations : [];
      state.prepCitationsByKey = prepStudioRes.value.citations_by_key && typeof prepStudioRes.value.citations_by_key === 'object'
        ? prepStudioRes.value.citations_by_key
        : {};
      state.prepStudioSummary = prepStudioRes.value.summary || null;
      if (!state.selectedPrepModuleId && state.prepModules.length) {
        state.selectedPrepModuleId = state.prepModules[0].id;
      }
    } else {
      state.prepModules = [];
      state.prepCitations = [];
      state.prepCitationsByKey = {};
      state.prepStudioSummary = null;
    }
    if (practiceRes.status === 'fulfilled' && practiceRes.value && Array.isArray(practiceRes.value.problems)) {
      state.practiceProblems = practiceRes.value.problems;
      if (!state.selectedPracticeId || !state.practiceProblems.some((p) => p && p.id === state.selectedPracticeId)) {
        state.selectedPracticeId = state.practiceProblems[0]?.id || '';
      }
    } else {
      state.practiceProblems = [];
    }
    state.swarmStatus = swarmRes.status === 'fulfilled' && swarmRes.value ? swarmRes.value : null;
    state.demoInfo = demoRes.status === 'fulfilled' ? demoRes.value : null;
    if (state.activeTab === 'vault') {
      ensureLiveVaultEnvelopeLoaded();
    }

    state.meta = {
      campaignName: ledger.campaignName || preStats?.campaignName || state.meta.campaignName,
      updatedAt: ledger.updatedAt || preStats?.updatedAt || '',
      dailyGoal: Number(ledger.dailyGoal || preStats?.totals?.dailyGoal || 100),
    };
    state.applications = Array.isArray(ledger.applications) ? ledger.applications : [];
    state.stats = computeDashboardStats(state.applications, state.meta, preStats);
    state.charts = computeDashboardCharts(state.stats);
    const [prepPacks] = await Promise.all([fetchLivePrepPacks(state.applications), fetchApplyQueue()]);
    state.livePrepPacks = prepPacks;

    renderDemoBar();
    updateVaultAvailabilityUi();
    updateLiveSyncUi();
    renderAll();
    applyPendingScrollRestore();
    startLiveAutoSync();
    if (state.selectedPracticeId) {
      fetchPracticeAttempts(state.selectedPracticeId);
    }
  }

  async function loadData() {
    // The WASM engine loads concurrently with the live probe; neither blocks the other.
    const [isLive] = await Promise.all([probeLocalLiveApi(), rustEngineReady]);
    if (isLive) {
      await loadLocalLiveData();
      if (state.activeTab === 'workstyle') wsaLoadHistory();
      return;
    }

    if (hasDemoQueryParam()) {
      state.demoInfo = {
        demo: true,
        vaultPassphrase: 'huntos-demo-2026',
        recruiterLockCompany: 'apex-quant-labs',
        capCompany: 'nimbus-cloud',
        interviewOpportunityId: 'helios-silicon-gpu-01',
      };
      renderDemoBar();
    }

    const [appsRes, statsRes, vaultRes] = await Promise.allSettled([
      fetch('./data/applications.json', { cache: 'no-cache' }).then((r) => {
        if (!r.ok) throw new Error(`HTTP ${r.status}`);
        return r.json();
      }),
      fetch('./data/stats.json', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
      fetch('./data/encrypted-vault.json', { cache: 'no-cache' }).then((r) => (r.ok ? r.json() : null)),
    ]);

    if (vaultRes.status === 'fulfilled' && vaultRes.value) {
      state.vaultEnvelope = vaultRes.value;
      updateVaultAvailabilityUi();
    } else {
      updateVaultAvailabilityUi();
    }

    if (appsRes.status !== 'fulfilled') {
      const banner = $('banner');
      banner.textContent =
        'Unable to load ./data/applications.json. Serve this directory over HTTP (e.g., python3 -m http.server -d docs 8080) or run `hunt serve`.';
      banner.classList.remove('hidden');
      $('ledger-tbody').innerHTML = '<tr><td colspan="9" class="empty-cell">No ledger data loaded.</td></tr>';
      renderDeadlinesSection();
      renderDiscoverView();
      renderApplyView();
      renderResumesView();
      renderAnswersView();
      renderB2bCrmSection();
      renderThreadsView();
      renderPrepView();
      renderPracticeView();
      renderSwarmView();
      updateLiveSyncUi();
      return;
    }

    const ledger = appsRes.value || {};
    const preStats = statsRes.status === 'fulfilled' ? statsRes.value : null;
    state.meta = {
      campaignName: ledger.campaignName || state.meta.campaignName,
      updatedAt: ledger.updatedAt || preStats?.updatedAt || '',
      dailyGoal: Number(ledger.dailyGoal || preStats?.totals?.dailyGoal || 100),
    };
    state.applications = Array.isArray(ledger.applications) ? ledger.applications : [];
    state.stats = computeDashboardStats(state.applications, state.meta, preStats);
    state.charts = computeDashboardCharts(state.stats);

    updateLiveSyncUi();
    renderAll();
    applyPendingScrollRestore();
  }

  // --- WebCrypto AES-256-GCM Client-Side Vault Decrypt ---------------------
  function base64ToBytes(b64) {
    const binary = atob(b64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    return bytes;
  }

  async function decryptVaultEnvelope(envelope, passphrase) {
    if (!envelope || typeof envelope !== 'object') {
      throw new Error('No encrypted vault envelope loaded.');
    }
    if (!passphrase || !passphrase.length) {
      throw new Error('Passphrase is required.');
    }
    if (envelope.version !== 1 || envelope.kdf !== 'PBKDF2-SHA256' || envelope.cipher !== 'AES-256-GCM') {
      throw new Error('Unsupported encrypted vault envelope format.');
    }
    if (!window.crypto || !window.crypto.subtle) {
      throw new Error('WebCrypto subtle API requires HTTPS or localhost.');
    }

    const salt = base64ToBytes(envelope.salt_b64);
    const iv = base64ToBytes(envelope.iv_b64);
    const ciphertext = base64ToBytes(envelope.ciphertext_b64);
    const iterations = Number(envelope.iterations || 210000);

    const enc = new TextEncoder();
    const keyMaterial = await window.crypto.subtle.importKey(
      'raw',
      enc.encode(passphrase),
      'PBKDF2',
      false,
      ['deriveKey']
    );

    const aesKey = await window.crypto.subtle.deriveKey(
      {
        name: 'PBKDF2',
        salt,
        iterations,
        hash: 'SHA-256',
      },
      keyMaterial,
      { name: 'AES-GCM', length: 256 },
      false,
      ['decrypt']
    );

    let plainBuf;
    try {
      plainBuf = await window.crypto.subtle.decrypt({ name: 'AES-GCM', iv }, aesKey, ciphertext);
    } catch (_) {
      throw new Error('Decryption failed: invalid passphrase or tampered ciphertext.');
    }

    const plainText = new TextDecoder().decode(plainBuf);
    return JSON.parse(plainText);
  }

  function updateVaultAvailabilityUi() {
    const pill = $('vault-status-pill');
    const dot = $('vault-tab-dot');
    const avail = $('vault-availability');

    if (state.mode === 'local_live') {
      $('threads-refresh-btn').classList.remove('hidden');
    }

    if (state.vaultUnlockedData) {
      pill.textContent = state.mode === 'local_live' ? 'Live SQLite · Vault Unlocked' : 'Vault Unlocked';
      pill.className = 'pill pill-vault-unlocked';
      dot.classList.remove('hidden');
      $('vault-locked-view').classList.add('hidden');
      $('vault-unlocked-view').classList.remove('hidden');
      $('vault-lock-btn').classList.remove('hidden');
      renderUnlockedVault();
      renderThreadsView();
      renderPrepView();
      return;
    }

    $('vault-locked-view').classList.remove('hidden');
    $('vault-unlocked-view').classList.add('hidden');
    $('vault-lock-btn').classList.add('hidden');

    if (state.mode === 'local_live') {
      pill.textContent = 'Live Local SQLite';
      pill.className = 'pill pill-vault-unlocked';
      dot.classList.toggle('hidden', !state.vaultEnvelope);
      avail.textContent = state.vaultEnvelope
        ? `Connected to live local SQLite (\`hunt serve\`) with encrypted vault available (v${state.vaultEnvelope.version}, ${state.vaultEnvelope.kdf}, ${state.vaultEnvelope.cipher}). Enter passphrase to test WebCrypto decryption in-browser.`
        : 'Connected to live local HuntOS SQLite server (`hunt serve`). Recruiter threads and interview prep packs are available directly in their tabs.';
      return;
    }

    if (state.vaultEnvelope) {
      pill.textContent = 'Vault Detected (Locked)';
      pill.className = 'pill pill-vault-ready';
      dot.classList.remove('hidden');
      avail.textContent = `Encrypted vault detected (v${state.vaultEnvelope.version}, ${state.vaultEnvelope.kdf}, ${state.vaultEnvelope.iterations} iterations, ${state.vaultEnvelope.cipher}). Enter passphrase to decrypt locally.`;
    } else {
      pill.textContent = 'Public Mode';
      pill.className = 'pill';
      dot.classList.add('hidden');
      avail.textContent = 'No ./data/encrypted-vault.json published on this host. You may load a local encrypted-vault.json file below to decrypt offline.';
    }
  }

  function renderUnlockedVault() {
    const data = state.vaultUnlockedData || {};
    const threads = data.recruiter_threads || data.recruiterThreads || data.threads || [];
    const packs = data.interview_packs || data.interviewPacks || [];
    const opps = data.opportunities || data.applications || [];

    const threadsEl = $('vault-threads');
    if (!threads.length) {
      threadsEl.innerHTML = '<div class="vault-item">No recruiter threads stored in this vault snapshot.</div>';
    } else {
      threadsEl.innerHTML = threads
        .map((th) => {
          const msgs = Array.isArray(th.messages) ? th.messages : [];
          return `
            <article class="vault-item">
              <div class="vault-item-head">
                <span>${esc(th.company_slug || th.companySlug || 'Company')} · ${esc(th.counterpart_label || th.counterpartLabel || 'Recruiter')}</span>
                <span class="chip">${esc(th.channel || 'email')}</span>
              </div>
              ${msgs
                .map((m) => {
                  const st = m.approval_state?.state || m.approvalState?.state || 'recorded';
                  return `<div class="vault-msg"><strong>${esc(m.direction || '')} [${esc(st)}]</strong>: ${esc(m.body || '')}</div>`;
                })
                .join('')}
            </article>
          `;
        })
        .join('');
    }

    const packsEl = $('vault-prep-packs');
    if (!packs.length) {
      packsEl.innerHTML = '<div class="vault-item">No interview prep packs stored in this vault snapshot.</div>';
    } else {
      packsEl.innerHTML = packs
        .map((pk) => {
          const topics = Array.isArray(pk.prep_topics || pk.prepTopics) ? pk.prep_topics || pk.prepTopics : [];
          return `
            <article class="vault-item">
              <div class="vault-item-head">
                <span>${esc(pk.company_slug || pk.companySlug || '')} / ${esc(pk.opportunity_id || pk.opportunityId || '')}</span>
                <span class="chip">${esc(pk.resume_artifact || pk.resumeArtifact || '')}</span>
              </div>
              <div>${esc(pk.jd_summary || pk.jdSummary || '')}</div>
              <div class="vault-msg">${topics.map((t) => `<span class="chip">${esc(t)}</span>`).join(' ')}</div>
            </article>
          `;
        })
        .join('');
    }

    const notesEl = $('vault-private-notes');
    const withNotes = opps.filter((o) => o && o.notes);
    if (!withNotes.length) {
      notesEl.innerHTML = '<div class="vault-item">No private opportunity notes in vault.</div>';
    } else {
      notesEl.innerHTML = withNotes
        .slice(0, 40)
        .map(
          (o) => `
            <article class="vault-item">
              <div class="vault-item-head">
                <span>${esc(o.company_name || o.company || '')} — ${esc(o.role || '')}</span>
                <span class="chip">${esc(o.status || '')}</span>
              </div>
              <div>${esc(o.notes || '')}</div>
            </article>
          `
        )
        .join('');
    }
  }

  // --- Rendering -----------------------------------------------------------
  function renderAll() {
    renderHeaderAndKpis();
    renderDeadlinesSection();
    renderCharts();
    renderLedger();
    renderDiscoverView();
    renderWatchlistView();
    renderApplyView();
    renderResumesView();
    renderAnswersView();
    renderContracts();
    renderB2bCrmSection();
    renderFundraisingView();
    if (state.activeTab === 'fundraising' && state.mode === 'local_live' && !state.fundraisingLoaded) {
      fetchFundraising();
    }
    renderThreadsView();
    renderPrepView();
    renderPracticeView();
    renderSwarmView();
    renderSwarmOverview();
  }

  function renderSwarmView() {
    const isLive = state.mode === 'local_live';
    const staticNotice = $('swarm-static-notice');
    const liveWrap = $('swarm-live-wrap');
    const refreshBtn = $('swarm-refresh-btn');
    const countPill = $('swarm-count-pill');

    if (staticNotice) staticNotice.classList.toggle('hidden', isLive);
    if (liveWrap) liveWrap.classList.toggle('hidden', !isLive);
    if (refreshBtn) refreshBtn.classList.toggle('hidden', !isLive);

    const status = state.swarmStatus || {};
    const messages = Array.isArray(status.messages) ? status.messages : [];
    const proposals = Array.isArray(status.proposals) ? status.proposals : [];
    if (countPill) {
      const count = messages.length + proposals.length;
      countPill.textContent = String(count);
      countPill.classList.toggle('hidden', !isLive || count === 0);
    }

    if (!isLive) return;
    renderSwarmStatusStrip(status);
    renderSwarmChatLog(messages);
    renderSwarmConversations(Array.isArray(status.conversations) ? status.conversations : []);
    renderSwarmProposals(proposals);
    if (!state.swarmOverview) fetchSwarmOverview();
  }

  async function fetchSwarmOverview() {
    const note = $('swarm-overview-note');
    try {
      const resp = await fetch('/api/swarm/overview', { cache: 'no-cache' });
      if (!resp.ok) throw new Error(`overview request failed (${resp.status})`);
      const data = await resp.json();
      if (!data || data.status !== 'export') throw new Error('unexpected overview document');
      state.swarmOverview = data;
      if (note) note.textContent = 'Read-only view of the local agent board. The board file stays authoritative; this panel never writes to it.';
    } catch (err) {
      state.swarmOverview = null;
      if (note) note.textContent = `Swarm overview unavailable: ${err.message || err}`;
    }
    renderSwarmOverview();
  }

  function renderSwarmOverview() {
    const titleEl = $('swarm-overview-title');
    const doc = state.swarmOverview;
    if (titleEl) titleEl.textContent = doc && doc.title ? String(doc.title) : 'No board title';

    const pane = state.swarmOverviewPane || 'overview';
    document.querySelectorAll('#swarm-overview-panes [data-overview-pane]').forEach((btn) => {
      const active = btn.getAttribute('data-overview-pane') === pane;
      btn.classList.toggle('is-active', active);
      btn.setAttribute('aria-selected', active ? 'true' : 'false');
    });
    const panes = {
      overview: $('swarm-overview-pane'),
      roster: $('swarm-roster-pane'),
      tasks: $('swarm-tasks-pane'),
      claims: $('swarm-claims-pane'),
      messages: $('swarm-messages-pane'),
    };
    for (const [name, el] of Object.entries(panes)) {
      if (el) el.classList.toggle('hidden', name !== pane);
    }

    renderOverviewGoal(doc);
    renderOverviewRoster(doc);
    renderOverviewTasks(doc);
    renderOverviewClaims(doc);
    renderOverviewMessages(doc);
  }

  function emptyOverviewNote(el, text) {
    el.replaceChildren();
    el.appendChild(createEl('div', 'vault-item', text));
  }

  function renderOverviewGoal(doc) {
    const el = $('swarm-overview-pane');
    if (!el) return;
    if (!doc) {
      emptyOverviewNote(el, 'No board loaded. Launch hunt serve with a board, then refresh.');
      return;
    }
    el.replaceChildren();
    const overview = doc.overview || {};
    const plan = overview.plan && typeof overview.plan === 'object' ? overview.plan : null;
    const planGoal = plan && plan.goal && typeof plan.goal === 'object' ? plan.goal : null;
    const goal = createEl('article', 'vault-item');
    goal.appendChild(createEl('strong', '', 'Goal'));
    if (overview.goal) {
      goal.appendChild(createEl('p', '', overview.goal));
    } else if (planGoal && planGoal.title) {
      const line = planGoal.line ? ` — ${planGoal.line}` : '';
      goal.appendChild(createEl('p', '', `${planGoal.title}${line}`));
    } else {
      goal.appendChild(createEl('p', '', 'No goal set.'));
    }
    el.appendChild(goal);

    const groups = Array.isArray(overview.groups) ? overview.groups : [];
    const planThreads = !groups.length && plan && Array.isArray(plan.threads) ? plan.threads : [];
    const planTasks = plan && plan.tasks && typeof plan.tasks === 'object' ? plan.tasks : {};
    if (!groups.length && !planThreads.length) {
      el.appendChild(createEl('div', 'vault-item', 'No work groups yet.'));
    }
    for (const thread of planThreads) {
      if (!thread || !thread.title || !Array.isArray(thread.tasks)) continue;
      const card = createEl('article', 'vault-item');
      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', '', thread.title));
      head.appendChild(createEl('span', 'chip', 'plan'));
      card.appendChild(head);
      if (thread.goal) card.appendChild(createEl('p', 'card-desc', thread.goal));
      const meta = createEl('div', 'role-meta');
      for (const name of thread.tasks) {
        if (typeof name !== 'string' || !name) continue;
        const summary = typeof planTasks[name] === 'string' ? planTasks[name] : '';
        meta.appendChild(createEl('span', 'chip', summary ? `${name}: ${summary}` : name));
      }
      card.appendChild(meta);
      el.appendChild(card);
    }
    for (const group of groups) {
      const card = createEl('article', 'vault-item');
      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', '', group.title || group.id || 'group'));
      head.appendChild(createEl('span', 'chip', group.status || 'pending'));
      card.appendChild(head);
      const meta = createEl('div', 'role-meta');
      if (group.owner) meta.appendChild(createEl('span', 'chip', `owner ${group.owner}`));
      meta.appendChild(createEl('span', 'card-desc tabular', `position ${group.position ?? 0}`));
      card.appendChild(meta);
      if (group.summary) card.appendChild(createEl('p', 'card-desc', group.summary));
      el.appendChild(card);
    }

    const artifacts = Array.isArray(overview.artifacts) ? overview.artifacts : [];
    const timeline = createEl('article', 'vault-item');
    timeline.appendChild(createEl('strong', '', 'Artifact timeline'));
    if (!artifacts.length) {
      timeline.appendChild(createEl('p', 'card-desc', 'No artifacts yet.'));
    }
    const list = createEl('ul', 'swarm-overview-list');
    for (const artifact of artifacts) {
      const item = createEl('li', '');
      item.appendChild(createEl('span', 'chip', artifact.kind || 'note'));
      item.appendChild(document.createTextNode(` ${artifact.title || artifact.id || ''}`));
      if (artifact.target) item.appendChild(createEl('span', 'card-desc', ` — ${artifact.target}`));
      item.appendChild(createEl('span', 'card-desc tabular', ` at ${artifact.created_at ?? ''}`));
      list.appendChild(item);
    }
    timeline.appendChild(list);
    el.appendChild(timeline);

    const edges = Array.isArray(doc.edges) ? doc.edges : [];
    const mentions = createEl('article', 'vault-item');
    mentions.appendChild(createEl('strong', '', 'Mention edges'));
    if (!edges.length) {
      mentions.appendChild(createEl('p', 'card-desc', 'No mention edges.'));
    } else {
      const edgeList = createEl('ul', 'swarm-overview-list');
      for (const edge of edges) {
        const item = createEl('li', '');
        item.textContent = `${edge.from || ''} → ${edge.to || ''} · ${edge.count ?? 0} · last seq ${edge.last_seq ?? ''}`;
        edgeList.appendChild(item);
      }
      mentions.appendChild(edgeList);
    }
    el.appendChild(mentions);
  }

  // Unread is board head minus last_read_seq. A missing cursor counts as 0.
  // A missing or zero head is unread 0.
  function overviewUnread(doc, agent) {
    const head = Number(doc?.head);
    if (!Number.isFinite(head) || head <= 0) return 0;
    const last = Number(agent?.last_read_seq) || 0;
    return Math.max(0, head - last);
  }

  function renderOverviewRoster(doc) {
    const el = $('swarm-roster-pane');
    if (!el) return;
    const agents = Array.isArray(doc?.agents) ? doc.agents : [];
    if (!agents.length) {
      emptyOverviewNote(el, 'No agents have joined this board.');
      return;
    }
    el.replaceChildren();
    for (const agent of agents) {
      const card = createEl('article', 'vault-item');
      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('strong', '', agent.agent || 'agent'));
      head.appendChild(createEl('span', 'chip', agent.state || 'active'));
      card.appendChild(head);
      const meta = createEl('div', 'role-meta');
      meta.appendChild(createEl('span', 'chip', agent.harness || 'harness'));
      meta.appendChild(createEl('span', 'chip', agent.role || 'role'));
      if (agent.model) meta.appendChild(createEl('span', 'chip', agent.model));
      if (agent.workspace_mode) meta.appendChild(createEl('span', 'chip', agent.workspace_mode));
      meta.appendChild(createEl('span', 'chip', `unread ${overviewUnread(doc, agent)}`));
      card.appendChild(meta);
      const parked = agent.parked_on == null ? 'not parked' : `parked after seq ${agent.parked_on}`;
      card.appendChild(createEl('p', 'card-desc', parked));
      el.appendChild(card);
    }
  }

  function renderOverviewTasks(doc) {
    const el = $('swarm-tasks-pane');
    if (!el) return;
    const tasks = Array.isArray(doc?.tasks) ? doc.tasks : [];
    if (!tasks.length) {
      emptyOverviewNote(el, 'No tasks on this board.');
      return;
    }
    el.replaceChildren();
    const ordered = tasks.slice().sort((a, b) => String(a.id).localeCompare(String(b.id)));
    for (const task of ordered) {
      const card = createEl('article', 'vault-item');
      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', '', `${task.id}: ${task.title || ''}`));
      head.appendChild(createEl('span', 'chip', task.status || 'pending'));
      card.appendChild(head);
      const deps = Array.isArray(task.depends_on) && task.depends_on.length
        ? `depends on ${task.depends_on.join(', ')}`
        : 'no dependencies';
      const meta = createEl('div', 'role-meta');
      meta.appendChild(createEl('span', 'card-desc', deps));
      if (task.owner) meta.appendChild(createEl('span', 'chip', `owner ${task.owner}`));
      const artifacts = Array.isArray(task.artifact_refs) ? task.artifact_refs.filter(Boolean) : [];
      if (artifacts.length) meta.appendChild(createEl('span', 'card-desc', `artifacts: ${artifacts.join(', ')}`));
      card.appendChild(meta);
      el.appendChild(card);
    }
  }

  function renderOverviewClaims(doc) {
    const el = $('swarm-claims-pane');
    if (!el) return;
    el.replaceChildren();
    const sections = [
      ['Active claims', Array.isArray(doc?.claims) ? doc.claims : [], false],
      ['Stale claims', Array.isArray(doc?.stale_claims) ? doc.stale_claims : [], true],
    ];
    for (const [label, rows, stale] of sections) {
      const card = createEl('article', 'vault-item');
      card.appendChild(createEl('strong', '', label));
      if (!rows.length) {
        card.appendChild(createEl('p', 'card-desc', 'None.'));
      }
      const list = createEl('ul', 'swarm-overview-list');
      for (const claim of rows) {
        const item = createEl('li', stale ? 'swarm-stale' : '');
        item.textContent = `${claim.resource} held by ${claim.agent}, expires ${claim.expires_at}`;
        if (claim.note) item.appendChild(createEl('span', 'card-desc', ` — ${claim.note}`));
        list.appendChild(item);
      }
      card.appendChild(list);
      el.appendChild(card);
    }
  }

  function renderOverviewMessages(doc) {
    const list = $('swarm-messages-list');
    const select = $('swarm-msg-agent');
    if (!list || !select) return;
    const agents = Array.isArray(doc?.agents) ? doc.agents : [];
    const current = state.swarmMessageFilters.agent;
    const wanted = agents.map((agent) => String(agent.agent || ''));
    const existing = [...select.options].slice(1).map((option) => option.value);
    if (existing.join('|') !== wanted.join('|')) {
      while (select.options.length > 1) select.remove(1);
      for (const name of wanted) {
        const option = document.createElement('option');
        option.value = name;
        option.textContent = name;
        select.appendChild(option);
      }
      select.value = wanted.includes(current) ? current : '';
      state.swarmMessageFilters.agent = select.value;
    }

    const filters = state.swarmMessageFilters;
    const messages = (Array.isArray(doc?.messages) ? doc.messages : []).filter((message) => {
      if (filters.agent && message.from !== filters.agent && message.to !== filters.agent) return false;
      if (filters.topic && String(message.topic || '') !== filters.topic) return false;
      if (filters.query && !String(message.body || '').toLowerCase().includes(filters.query)) return false;
      return true;
    });
    list.replaceChildren();
    if (!messages.length) {
      list.appendChild(createEl('div', 'vault-item', 'No messages match this filter.'));
      return;
    }
    for (const message of messages) {
      const card = createEl('article', 'vault-item');
      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', 'chip tabular', `#${message.seq}`));
      head.appendChild(createEl('span', '', String(message.from || '')));
      head.appendChild(createEl('span', 'card-desc', `to ${message.to || 'everyone'}`));
      head.appendChild(createEl('span', 'chip', String(message.topic || '')));
      card.appendChild(head);
      card.appendChild(createEl('p', '', message.body || ''));
      list.appendChild(card);
    }
  }

  function renderSwarmStatusStrip(status) {
    const strip = $('swarm-status-strip');
    if (!strip) return;
    strip.replaceChildren();

    const lsOn = Boolean(status.antigravity_ls_connected);
    const dispatchBtn = $('swarm-dispatch-btn');
    const sendBtn = $('swarm-chat-send');
    if (dispatchBtn) {
      dispatchBtn.classList.toggle('btn-primary', lsOn);
      dispatchBtn.title = lsOn
        ? 'Dispatch directly to the connected Antigravity Language Server'
        : 'Local standalone mode — launch hunt serve inside an Antigravity session to spawn live conversations';
    }
    if (sendBtn) {
      sendBtn.classList.toggle('btn-primary', !lsOn);
    }

    strip.appendChild(
      createEl(
        'span',
        `pill ${lsOn ? 'swarm-pill-connected' : 'swarm-pill-warn'}`,
        `Antigravity LS: ${lsOn ? 'Connected' : 'Local Standalone'}`
      )
    );

    const gemOn = Boolean(status.gemini_api_configured);
    strip.appendChild(
      createEl(
        'span',
        `pill ${gemOn ? 'pill-vault-unlocked' : 'swarm-pill-warn'}`,
        `Gemini Co-Pilot: ${gemOn ? 'Ready' : 'Set GEMINI_API_KEY'}`
      )
    );

    if (status.active_conversation_id) {
      const cid = String(status.active_conversation_id);
      const href = safeConversationUrl(cid);
      if (href) {
        const link = createEl('a', 'pill swarm-pill-connected tabular', `Active: ${truncate(cid, 18)}`);
        link.href = href;
        link.title = `conversation://${cid}`;
        strip.appendChild(link);
      } else {
        strip.appendChild(createEl('span', 'pill tabular', `Active: ${truncate(cid, 18)}`));
      }
    }

    const db = status.db_summary || {};
    const submitted = Number(db.submitted_total ?? state.stats?.totals?.submitted ?? 0);
    const interviews = Number(db.interviews ?? state.stats?.totals?.interviews ?? 0);
    const queued = Number(db.queued ?? state.stats?.totals?.queued ?? 0);
    strip.appendChild(
      createEl(
        'span',
        'pill tabular',
        `Pipeline Pulse: ${submitted} submitted · ${interviews} interviews · ${queued} queued`
      )
    );
  }

  function renderSwarmChatLog(messages) {
    const logEl = $('swarm-chat-log');
    if (!logEl) return;
    logEl.replaceChildren();

    if (!messages.length && !state.swarmPendingPrompt) {
      logEl.appendChild(
        createEl(
          'div',
          'vault-item',
          'No Swarm Co-Pilot messages yet. Click a quick prompt above or ask a question about your live pipeline.'
        )
      );
      return;
    }

    for (const msg of messages) {
      const role = String(msg?.role || 'assistant').toLowerCase();
      const roleCls = role === 'user' ? 'swarm-msg-user' : role === 'assistant' ? 'swarm-msg-assistant' : '';
      const card = createEl('article', `swarm-msg ${roleCls}`);
      const head = createEl('div', 'vault-item-head');

      const left = createEl('div', 'role-meta');
      left.appendChild(createEl('strong', '', role.toUpperCase()));
      if (msg.mode) left.appendChild(createEl('span', 'chip', msg.mode));
      if (msg.conversation_id) {
        const href = safeConversationUrl(String(msg.conversation_id));
        if (href) {
          const link = createEl('a', 'link-a tabular', `conversation://${truncate(msg.conversation_id, 16)}`);
          link.href = href;
          left.appendChild(link);
        }
      }
      head.appendChild(left);

      if (msg.created_at) {
        head.appendChild(
          createEl('span', 'card-desc tabular', formatLocalTimestamp(msg.created_at))
        );
      }
      card.appendChild(head);
      card.appendChild(createEl('div', 'swarm-msg-body', msg.content || ''));
      logEl.appendChild(card);
    }

    if (state.swarmPendingPrompt) {
      const pendingUser = createEl('article', 'swarm-msg swarm-msg-user swarm-msg-pending');
      const uHead = createEl('div', 'vault-item-head');
      uHead.appendChild(createEl('strong', '', 'USER'));
      uHead.appendChild(createEl('span', 'chip', 'sending…'));
      pendingUser.appendChild(uHead);
      pendingUser.appendChild(createEl('div', 'swarm-msg-body', state.swarmPendingPrompt));
      logEl.appendChild(pendingUser);

      const pendingAsst = createEl('article', 'swarm-msg swarm-msg-assistant swarm-msg-pending');
      const aHead = createEl('div', 'vault-item-head');
      aHead.appendChild(createEl('strong', '', 'ASSISTANT'));
      aHead.appendChild(createEl('span', 'chip', 'thinking…'));
      pendingAsst.appendChild(aHead);
      pendingAsst.appendChild(createEl('div', 'swarm-msg-body', 'Analyzing live SQLite pipeline and drafting response…'));
      logEl.appendChild(pendingAsst);
    }

    requestAnimationFrame(() => {
      logEl.scrollTop = logEl.scrollHeight;
    });
  }

  function renderSwarmConversations(conversations) {
    const listEl = $('swarm-conversations-list');
    if (!listEl) return;
    listEl.replaceChildren();

    if (!conversations.length) {
      listEl.appendChild(
        createEl(
          'div',
          'vault-item',
          'No linked Antigravity conversations detected. Launch `hunt serve` inside an Antigravity session or click "Dispatch to Antigravity Swarm" to spawn one.'
        )
      );
      return;
    }

    for (const conv of conversations) {
      if (!conv || typeof conv !== 'object') continue;
      const cid = String(conv.id || conv.conversation_id || conv.conversationId || '');
      const title = String(conv.title || cid || 'Antigravity Conversation');
      const runRaw = String(conv.run_state || conv.runState || conv.status || 'IDLE').toUpperCase();
      const isRunning = runRaw.includes('RUN') || runRaw.includes('WORK');

      const card = createEl('article', 'vault-item');
      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', '', title));
      head.appendChild(
        createEl('span', `policy-badge ${isRunning ? 'swarm-run-running' : 'swarm-run-idle'}`, runRaw)
      );
      card.appendChild(head);

      const meta = createEl('div', 'role-meta');
      const href = safeConversationUrl(cid);
      if (href) {
        const link = createEl('a', 'link-a tabular', `conversation://${cid}`);
        link.href = href;
        meta.appendChild(link);
      } else if (cid) {
        meta.appendChild(createEl('span', 'chip tabular', cid));
      }
      if (cid) {
        const copyIdBtn = createEl('button', 'btn btn-sm btn-ghost', 'Copy ID');
        copyIdBtn.type = 'button';
        copyIdBtn.addEventListener('click', async () => {
          const ok = await copyPlainText(cid);
          if (ok) {
            copyIdBtn.textContent = 'Copied ✓';
            setTimeout(() => { copyIdBtn.textContent = 'Copy ID'; }, 1800);
          }
        });
        meta.appendChild(copyIdBtn);
      }
      const tags = Array.isArray(conv.tags) ? conv.tags : [];
      for (const tag of tags) {
        meta.appendChild(createEl('span', 'chip', tag));
      }
      card.appendChild(meta);
      listEl.appendChild(card);
    }
  }

  function renderSwarmProposals(proposals) {
    const listEl = $('swarm-proposals-list');
    if (!listEl) return;
    listEl.replaceChildren();

    if (!proposals.length) {
      listEl.appendChild(
        createEl('div', 'vault-item', 'No self-improvement proposals queued yet. Submit one above to queue a PR-gated branch task.')
      );
      return;
    }

    for (const p of proposals) {
      if (!p || typeof p !== 'object') continue;
      const card = createEl('article', 'vault-item');
      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', '', p.title || 'Proposal'));

      const badges = createEl('div', 'role-meta');
      if (p.target_area) badges.appendChild(createEl('span', 'chip', p.target_area));
      badges.appendChild(createEl('span', 'policy-badge policy-allowed', p.status || 'queued_for_pr'));
      head.appendChild(badges);
      card.appendChild(head);

      if (p.rationale) {
        card.appendChild(createEl('div', 'swarm-msg-body', p.rationale));
      }

      const footer = createEl('div', 'vault-msg role-meta');
      if (p.conversation_id) {
        const href = safeConversationUrl(String(p.conversation_id));
        if (href) {
          const link = createEl('a', 'link-a tabular', `conversation://${p.conversation_id}`);
          link.href = href;
          footer.appendChild(link);
        }
      }
      if (p.created_at) {
        footer.appendChild(
          createEl('span', 'card-desc tabular', String(p.created_at).slice(0, 19).replace('T', ' '))
        );
      }
      if (footer.childNodes.length) card.appendChild(footer);
      listEl.appendChild(card);
    }
  }

  function filteredPracticeProblems() {
    const f = state.practiceFilter;
    return state.practiceProblems.filter((p) => {
      if (!p) return false;
      if (f === 'custom') return p.source_tag === 'user_custom';
      if (f === 'easy' || f === 'medium' || f === 'hard') {
        return String(p.difficulty || '').toLowerCase() === f;
      }
      return true;
    });
  }

  function renderPracticeView() {
    const isLive = state.mode === 'local_live';
    const staticNotice = $('practice-static-notice');
    const liveWrap = $('practice-live-wrap');
    const newBtn = $('practice-new-btn');
    const countPill = $('practice-count-pill');
    const progressEl = $('practice-progress');

    if (staticNotice) staticNotice.classList.toggle('hidden', isLive);
    if (liveWrap) liveWrap.classList.toggle('hidden', !isLive);
    if (newBtn) newBtn.classList.toggle('hidden', !isLive);

    const total = state.practiceProblems.length;
    const solved = state.practiceProblems.filter((p) => p && p.solved === true).length;
    if (countPill) {
      countPill.textContent = String(total);
      countPill.classList.toggle('hidden', !isLive || total === 0);
    }
    if (progressEl) {
      progressEl.textContent = isLive ? `${solved} / ${total} Solved` : 'Static Mode';
    }
    updatePracticeTimerUi();

    if (!isLive) return;

    renderPracticeFilterPills();
    renderPracticeProblemList();
    renderPracticeDetail();
    renderPracticeResults();
    renderPracticeAttempts();
    renderPracticeSolution();
  }

  function renderPracticeFilterPills() {
    const pillsEl = $('practice-filter-pills');
    if (!pillsEl) return;
    pillsEl.replaceChildren();

    const probs = state.practiceProblems;
    const defs = [
      { key: 'all', label: 'All', count: probs.length },
      { key: 'easy', label: 'Easy', count: probs.filter((p) => String(p?.difficulty || '').toLowerCase() === 'easy').length },
      { key: 'medium', label: 'Medium', count: probs.filter((p) => String(p?.difficulty || '').toLowerCase() === 'medium').length },
      { key: 'hard', label: 'Hard', count: probs.filter((p) => String(p?.difficulty || '').toLowerCase() === 'hard').length },
      { key: 'custom', label: 'Custom', count: probs.filter((p) => p?.source_tag === 'user_custom').length },
    ];

    for (const d of defs) {
      const btn = createEl(
        'button',
        `status-pill-btn${state.practiceFilter === d.key ? ' is-active' : ''}`
      );
      btn.type = 'button';
      btn.appendChild(document.createTextNode(`${d.label} `));
      btn.appendChild(createEl('span', 'tabular', String(d.count)));
      btn.addEventListener('click', () => {
        state.practiceFilter = d.key;
        saveUiState();
        renderPracticeView();
      });
      pillsEl.appendChild(btn);
    }
  }

  function renderPracticeProblemList() {
    const listEl = $('practice-problem-list');
    if (!listEl) return;
    listEl.replaceChildren();

    const rows = filteredPracticeProblems();
    if (!rows.length) {
      listEl.appendChild(createEl('div', 'vault-item', 'No practice problems match this filter.'));
      return;
    }

    if (!rows.some((p) => p.id === state.selectedPracticeId)) {
      state.selectedPracticeId = rows[0].id;
    }

    for (const p of rows) {
      const isSelected = p.id === state.selectedPracticeId;
      const card = createEl('button', `practice-problem-card${isSelected ? ' is-selected' : ''}`);
      card.type = 'button';
      card.addEventListener('click', () => {
        if (state.selectedPracticeId !== p.id) {
          state.selectedPracticeId = p.id;
          state.practiceHintsOpen = false;
          saveUiState();
          renderPracticeProblemList();
          renderPracticeDetail();
          renderPracticeResults();
          fetchPracticeAttempts(p.id);
        }
      });

      card.appendChild(createEl('div', 'practice-problem-title', p.title || p.id));

      const meta = createEl('div', 'role-meta');
      const diff = String(p.difficulty || 'medium').toLowerCase();
      const diffCls = ['easy', 'medium', 'hard'].includes(diff) ? `diff-${diff}` : 'diff-medium';
      meta.appendChild(createEl('span', `diff-badge ${diffCls}`, diff));
      if (p.category) meta.appendChild(createEl('span', 'chip', p.category));
      if (p.source_tag === 'user_custom') {
        meta.appendChild(createEl('span', 'practice-custom-badge', 'Custom'));
      }
      if (p.solved === true) {
        meta.appendChild(createEl('span', 'practice-solved-badge', 'Solved ✓'));
      } else if (Number(p.attempt_count || 0) > 0) {
        meta.appendChild(
          createEl('span', 'chip tabular', `${p.best_passed ?? 0}/${p.total_tests ?? 0}`)
        );
      }
      card.appendChild(meta);
      listEl.appendChild(card);
    }
  }

  function renderPracticeDetail() {
    const prob = state.practiceProblems.find((p) => p && p.id === state.selectedPracticeId);
    const titleEl = $('practice-detail-title');
    const badgesEl = $('practice-detail-badges');
    const promptEl = $('practice-detail-prompt');
    const constraintsEl = $('practice-detail-constraints');
    const hintsBtn = $('practice-hints-toggle');
    const hintsList = $('practice-hints-list');
    const samplesEl = $('practice-sample-cases');
    const langSel = $('practice-lang');
    const codeEl = $('practice-code');
    const runBtn = $('practice-run-btn');

    if (!prob) {
      if (titleEl) titleEl.textContent = 'No problem selected';
      if (badgesEl) badgesEl.replaceChildren();
      if (promptEl) promptEl.textContent = 'Select a problem from the sidebar or add a custom problem to begin.';
      if (constraintsEl) constraintsEl.classList.add('hidden');
      if (hintsBtn) hintsBtn.classList.add('hidden');
      if (hintsList) hintsList.classList.add('hidden');
      if (samplesEl) samplesEl.replaceChildren();
      if (codeEl) codeEl.value = '';
      if (runBtn) runBtn.disabled = true;
      return;
    }

    if (runBtn) runBtn.disabled = false;
    if (titleEl) titleEl.textContent = prob.title || prob.id;

    if (badgesEl) {
      badgesEl.replaceChildren();
      const diff = String(prob.difficulty || 'medium').toLowerCase();
      const diffCls = ['easy', 'medium', 'hard'].includes(diff) ? `diff-${diff}` : 'diff-medium';
      badgesEl.appendChild(createEl('span', `diff-badge ${diffCls}`, diff));
      if (prob.category) badgesEl.appendChild(createEl('span', 'chip', prob.category));
      if (prob.source_tag === 'user_custom') {
        badgesEl.appendChild(createEl('span', 'practice-custom-badge', 'Custom'));
      }
      if (prob.solved === true) {
        badgesEl.appendChild(createEl('span', 'practice-solved-badge', 'Solved ✓'));
      } else {
        badgesEl.appendChild(
          createEl('span', 'chip tabular', `${prob.best_passed ?? 0}/${prob.total_tests ?? (prob.test_cases?.length || 0)} best`)
        );
      }
    }

    if (promptEl) renderSafeMarkdownInto(promptEl, prob.prompt_md || '');

    if (constraintsEl) {
      if (prob.constraints && String(prob.constraints).trim()) {
        constraintsEl.textContent = `Constraints:\n${prob.constraints}`;
        constraintsEl.classList.remove('hidden');
      } else {
        constraintsEl.textContent = '';
        constraintsEl.classList.add('hidden');
      }
    }

    const hints = Array.isArray(prob.hints) ? prob.hints.filter(Boolean) : [];
    if (hintsBtn && hintsList) {
      hintsList.replaceChildren();
      if (hints.length) {
        hintsBtn.classList.remove('hidden');
        hintsBtn.textContent = state.practiceHintsOpen
          ? `Hide Hints (${hints.length})`
          : `Show Hints (${hints.length})`;
        for (const h of hints) {
          hintsList.appendChild(createEl('li', '', h));
        }
        hintsList.classList.toggle('hidden', !state.practiceHintsOpen);
      } else {
        hintsBtn.classList.add('hidden');
        hintsList.classList.add('hidden');
      }
    }

    if (samplesEl) {
      samplesEl.replaceChildren();
      const cases = Array.isArray(prob.test_cases) ? prob.test_cases.slice(0, 3) : [];
      for (const tc of cases) {
        const card = createEl('div', 'practice-sample-card');
        card.appendChild(createEl('strong', '', tc.label || 'Sample'));
        card.appendChild(createEl('span', 'card-desc', 'Input'));
        card.appendChild(createEl('pre', 'practice-io-pre', tc.input ?? ''));
        card.appendChild(createEl('span', 'card-desc', 'Expected Output'));
        card.appendChild(createEl('pre', 'practice-io-pre', tc.expected_output ?? ''));
        samplesEl.appendChild(card);
      }
    }

    const lang = state.practiceLang || 'python';
    if (langSel) langSel.value = lang;
    if (codeEl) {
      const key = practiceDraftKey(prob.id, lang);
      const nextCode = state.practiceDirty.has(key)
        ? (state.practiceDrafts.get(key) ?? '')
        : getPracticeStarterCode(prob, lang);
      if (codeEl.value !== nextCode) {
        codeEl.value = nextCode;
      }
    }
  }

  function renderPracticeResults() {
    const box = $('practice-results');
    if (!box) return;
    box.replaceChildren();

    const last = state.practiceLastRun;
    if (!last || last.problemId !== state.selectedPracticeId || !last.response) {
      box.classList.add('hidden');
      return;
    }

    box.classList.remove('hidden');
    const r = last.response;
    const isPass = Boolean(r.all_passed);

    const summary = createEl('div', `practice-results-summary ${isPass ? 'is-pass' : 'is-fail'}`);
    summary.appendChild(
      createEl(
        'span',
        '',
        isPass
          ? `ALL PASSED · ${r.passed ?? 0} / ${r.total ?? 0} tests`
          : `${r.passed ?? 0} / ${r.total ?? 0} PASSED`
      )
    );
    summary.appendChild(createEl('span', 'tabular', `${r.runtime_ms ?? 0} ms`));
    box.appendChild(summary);

    if (r.compile_error) {
      const errWrap = createEl('div', 'practice-result-card is-fail');
      errWrap.appendChild(createEl('strong', '', 'Compiler / Runtime Error'));
      errWrap.appendChild(createEl('pre', 'practice-io-pre', r.compile_error));
      box.appendChild(errWrap);
    }

    const results = Array.isArray(r.results) ? r.results : [];
    for (const tc of results) {
      const card = createEl('div', `practice-result-card ${tc.passed ? 'is-pass' : 'is-fail'}`);
      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', '', tc.label || 'Test Case'));

      const right = createEl('div', 'role-meta');
      const statusText = tc.timed_out ? 'TIMEOUT' : tc.passed ? 'PASS' : 'FAIL';
      right.appendChild(createEl('span', `gate-badge ${tc.passed ? 'gate-pass' : 'gate-fail'}`, statusText));
      right.appendChild(createEl('span', 'chip tabular', `${tc.elapsed_ms ?? 0} ms`));
      head.appendChild(right);
      card.appendChild(head);

      const grid = createEl('div', 'practice-result-grid');

      const colIn = document.createElement('div');
      colIn.appendChild(createEl('span', 'card-desc', 'Input'));
      colIn.appendChild(createEl('pre', 'practice-io-pre', tc.input ?? ''));
      grid.appendChild(colIn);

      const colExp = document.createElement('div');
      colExp.appendChild(createEl('span', 'card-desc', 'Expected Output'));
      colExp.appendChild(createEl('pre', 'practice-io-pre', tc.expected_output ?? ''));
      grid.appendChild(colExp);

      const colAct = document.createElement('div');
      colAct.appendChild(createEl('span', 'card-desc', 'Actual Output'));
      colAct.appendChild(createEl('pre', 'practice-io-pre', tc.actual_output ?? ''));
      grid.appendChild(colAct);

      card.appendChild(grid);

      if (tc.stderr && String(tc.stderr).trim()) {
        card.appendChild(createEl('span', 'card-desc', 'stderr'));
        card.appendChild(createEl('pre', 'practice-io-pre', tc.stderr));
      }

      box.appendChild(card);
    }
  }

  function renderPracticeAttempts() {
    const listEl = $('practice-attempts');
    if (!listEl) return;
    listEl.replaceChildren();

    const attempts = Array.isArray(state.practiceAttempts) ? state.practiceAttempts : [];
    if (!attempts.length) {
      listEl.appendChild(createEl('div', 'vault-item', 'No local test runs recorded for this problem yet.'));
      return;
    }

    for (const att of attempts) {
      const row = createEl('div', 'vault-item');
      const head = createEl('div', 'vault-item-head');
      const passed = Number(att.passed_tests ?? 0);
      const total = Number(att.total_tests ?? 0);
      const allOk = total > 0 && passed >= total;

      const left = createEl('div', 'role-meta');
      left.appendChild(createEl('span', `gate-badge ${allOk ? 'gate-pass' : 'gate-fail'}`, `${passed}/${total} passed`));
      left.appendChild(createEl('span', 'chip', att.language || 'python'));
      left.appendChild(createEl('span', 'chip tabular', `${att.runtime_ms ?? 0} ms`));
      head.appendChild(left);

      head.appendChild(
        createEl('span', 'card-desc tabular', formatLocalTimestamp(att.created_at))
      );
      row.appendChild(head);

      if (att.notes && String(att.notes).trim()) {
        row.appendChild(createEl('div', 'vault-msg', att.notes));
      }
      listEl.appendChild(row);
    }
  }

  function renderPracticeSolution() {
    const panel = $('practice-solution-panel');
    if (!panel) return;
    panel.replaceChildren();

    const sol = state.practiceSolution;
    if (!sol || typeof sol !== 'object') {
      panel.classList.add('hidden');
      return;
    }

    panel.classList.remove('hidden');

    if (sol.note) {
      panel.appendChild(createEl('div', 'readonly-note', sol.note));
    }

    const head = createEl('div', 'practice-solution-head');
    head.appendChild(createEl('h4', '', sol.title || 'Analyzed Problem'));
    const badges = createEl('div', 'role-meta');
    const diff = String(sol.difficulty || 'medium').toLowerCase();
    const diffCls = ['easy', 'medium', 'hard'].includes(diff) ? `diff-${diff}` : 'diff-medium';
    badges.appendChild(createEl('span', `diff-badge ${diffCls}`, diff));
    if (sol.category) badges.appendChild(createEl('span', 'chip', sol.category));
    if (sol.time_complexity) badges.appendChild(createEl('span', 'complexity-pill-time', `Time: ${sol.time_complexity}`));
    if (sol.space_complexity) badges.appendChild(createEl('span', 'complexity-pill-space', `Space: ${sol.space_complexity}`));
    head.appendChild(badges);
    panel.appendChild(head);

    if (sol.problem_summary) {
      panel.appendChild(createEl('div', 'practice-prompt', sol.problem_summary));
    }

    const steps = Array.isArray(sol.reasoning_steps) ? sol.reasoning_steps.filter(Boolean) : [];
    if (steps.length) {
      panel.appendChild(createEl('strong', '', 'Concise Reasoning Steps'));
      const ol = createEl('ol', 'practice-reasoning-list');
      for (const step of steps) {
        ol.appendChild(createEl('li', '', step));
      }
      panel.appendChild(ol);
    }

    const edges = Array.isArray(sol.edge_cases) ? sol.edge_cases.filter(Boolean) : [];
    if (edges.length) {
      panel.appendChild(createEl('strong', '', 'Key Edge Cases'));
      const ul = createEl('ul', 'practice-edge-list');
      for (const edge of edges) {
        ul.appendChild(createEl('li', '', edge));
      }
      panel.appendChild(ul);
    }

    if (sol.solution_code && String(sol.solution_code).trim()) {
      panel.appendChild(createEl('strong', '', 'Reference Solution Code'));
      const pre = createEl('pre', 'prep-markdown');
      pre.appendChild(createEl('code', '', sol.solution_code));
      panel.appendChild(pre);
    }

    const actions = createEl('div', 'practice-solution-actions');
    if (sol.solution_code && String(sol.solution_code).trim()) {
      const loadBtn = createEl('button', 'btn btn-primary btn-sm', 'Load Code into Editor');
      loadBtn.type = 'button';
      loadBtn.addEventListener('click', () => {
        const codeEl = $('practice-code');
        const lang = $('practice-lang')?.value || state.practiceLang || 'python';
        const key = practiceDraftKey(state.selectedPracticeId, lang);
        state.practiceDrafts.set(key, sol.solution_code);
        state.practiceDirty.add(key);
        saveUiState();
        if (codeEl) {
          codeEl.value = sol.solution_code;
          codeEl.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
          codeEl.focus();
        }
        showPracticeFeedback('Loaded reference solution into the editor. Click "Run Tests Locally" to execute.', false);
      });
      actions.appendChild(loadBtn);
    }

    const saveBtn = createEl('button', 'btn btn-sm', 'Save as Practice Problem');
    saveBtn.type = 'button';
    saveBtn.addEventListener('click', () => saveSolvedAsPracticeProblem(sol, saveBtn));
    actions.appendChild(saveBtn);

    if (Array.isArray(sol.suggested_test_cases) && sol.suggested_test_cases.length) {
      actions.appendChild(
        createEl('span', 'chip tabular', `${sol.suggested_test_cases.length} suggested test case(s)`)
      );
    }
    panel.appendChild(actions);
  }

  function renderResumesView() {
    const isLive = state.mode === 'local_live';
    const isDemo = Boolean(state.demoInfo && state.demoInfo.demo);
    $('resume-studio').classList.toggle('hidden', !isLive || isDemo || state.liveResumesMode === 'demo');
    const modePill = $('resumes-mode-pill');
    const refreshBtn = $('resumes-refresh-btn');
    const staticNote = $('resumes-static-note');
    const summaryEl = $('resumes-summary');
    const listEl = $('resumes-list');
    const countPill = $('resumes-count-pill');

    if (modePill) {
      if (isLive) {
        modePill.textContent = isDemo || state.liveResumesMode === 'demo' ? 'Demo 1-Page Gate' : 'Live PDF Gate';
        modePill.className = 'pill pill-vault-unlocked tabular';
      } else {
        modePill.textContent = 'Static Mode';
        modePill.className = 'pill tabular';
      }
    }
    if (refreshBtn) refreshBtn.classList.toggle('hidden', !isLive);
    if (staticNote) staticNote.classList.toggle('hidden', isLive);
    if (!summaryEl || !listEl) return;

    summaryEl.replaceChildren();
    listEl.replaceChildren();

    if (isLive) {
      const resumes = Array.isArray(state.liveResumes) ? state.liveResumes : [];
      const passCount = resumes.filter((r) => String(r?.status || '').toLowerCase() === 'pass').length;
      const failCount = resumes.length - passCount;

      if (countPill) {
        countPill.textContent = String(resumes.length);
        countPill.classList.toggle('hidden', resumes.length === 0);
      }

      summaryEl.appendChild(createEl('span', 'pill tabular', `Total Resumes: ${resumes.length}`));
      summaryEl.appendChild(createEl('span', 'pill pill-vault-unlocked tabular', `Passed 1-Page Gate: ${passCount}`));
      if (failCount > 0) {
        summaryEl.appendChild(createEl('span', 'gate-badge gate-fail', `Blocked / Defects: ${failCount}`));
      }

      if (!resumes.length) {
        const empty = createEl('div', 'vault-item', 'No tailored PDF resumes discovered yet. Click Refresh Gate after configuring resumes.');
        listEl.appendChild(empty);
        return;
      }

      const usageByResume = new Map();
      for (const app of state.applications) {
        const key = String(app?.resume || '').trim();
        if (key) usageByResume.set(key, (usageByResume.get(key) || 0) + 1);
      }

      for (const r of resumes) {
        if (!r || typeof r !== 'object') continue;
        const isPass = String(r.status || '').toLowerCase() === 'pass';
        const pages = Number(r.page_count ?? 0);
        const defects = Array.isArray(r.defects) ? r.defects : [];
        const fname = r.filename || r.id || 'resume.pdf';
        const usageCount = usageByResume.get(fname) || 0;

        const card = createEl('article', `resume-card ${isPass ? 'is-pass' : 'is-fail'}`);
        const top = document.createElement('div');

        const head = createEl('div', 'resume-card-head');
        head.appendChild(createEl('span', 'resume-filename', fname));
        const badgeLabel = isPass
          ? `${pages > 0 ? pages : 1} / 1 page · PASS`
          : `${pages > 0 ? `${pages} pages — ` : ''}BLOCKED`;
        head.appendChild(createEl('span', `gate-badge ${isPass ? 'gate-pass' : 'gate-fail'}`, badgeLabel));
        top.appendChild(head);

        const metaRow = createEl('div', 'resume-meta-row');
        if (r.track) metaRow.appendChild(createEl('span', 'chip', r.track));
        const usageBtn = createEl(
          'button',
          'chip stat-filter-btn tabular',
          `${usageCount} ${usageCount === 1 ? 'app' : 'apps'}`
        );
        usageBtn.type = 'button';
        usageBtn.title = `Filter Application Ledger to ${fname}`;
        usageBtn.addEventListener('click', () => {
          state.filters.search = fname;
          const searchEl = $('search-input');
          if (searchEl) searchEl.value = fname;
          state.page = 1;
          saveUiState();
          switchTab('ledger');
          renderAll();
        });
        metaRow.appendChild(usageBtn);
        if (r.page_size) metaRow.appendChild(createEl('span', 'chip', r.page_size));
        if (r.sha256) {
          const shaChip = createEl('span', 'chip', `sha256:${String(r.sha256).slice(0, 12)}`);
          shaChip.title = String(r.sha256);
          metaRow.appendChild(shaChip);
        }
        if (r.grounded_claims_only === true) {
          metaRow.appendChild(createEl('span', 'chip', 'Grounded Claims Only'));
        }
        top.appendChild(metaRow);

        if (defects.length > 0) {
          const ul = createEl('ul', 'resume-defects');
          for (const d of defects) {
            ul.appendChild(createEl('li', '', d));
          }
          top.appendChild(ul);
        }

        card.appendChild(top);

        const footer = createEl('div', 'resume-card-footer');
        footer.appendChild(
          createEl(
            'span',
            'card-desc',
            isPass ? '1-page Letter invariant verified' : 'Blocked by 1-page / provenance hard gate'
          )
        );
        const verifyBtn = createEl('button', 'btn btn-sm', 'Re-Verify Gate');
        verifyBtn.type = 'button';
        verifyBtn.addEventListener('click', () => verifyResumeGate(r, verifyBtn));
        footer.appendChild(verifyBtn);
        card.appendChild(footer);

        listEl.appendChild(card);
      }
      return;
    }

    // Static read-only mode: aggregate unique resume variants from applications.json
    const map = new Map();
    let appsWithResume = 0;
    for (const app of state.applications) {
      const name = String(app?.resume || '').trim();
      if (!name) continue;
      appsWithResume += 1;
      if (!map.has(name)) {
        map.set(name, { filename: name, count: 0, submitted: 0, tracks: new Set() });
      }
      const rec = map.get(name);
      rec.count += 1;
      if (app.status === 'submitted' || app.status === 'interview') rec.submitted += 1;
      if (app.track) rec.tracks.add(app.track);
    }

    const variants = Array.from(map.values()).sort(
      (a, b) => b.count - a.count || a.filename.localeCompare(b.filename)
    );

    if (countPill) {
      countPill.textContent = String(variants.length);
      countPill.classList.toggle('hidden', variants.length === 0);
    }

    summaryEl.appendChild(createEl('span', 'pill tabular', `Unique Resume Variants: ${variants.length}`));
    summaryEl.appendChild(createEl('span', 'pill tabular', `Tracked Applications With Resume: ${appsWithResume}`));

    if (!variants.length) {
      listEl.appendChild(createEl('div', 'vault-item', 'No tailored resume variants recorded in this static snapshot yet.'));
      return;
    }

    for (const v of variants) {
      const card = createEl('article', 'resume-card');
      const head = createEl('div', 'resume-card-head');
      head.appendChild(createEl('span', 'resume-filename', v.filename));
      head.appendChild(
        createEl('span', 'gate-badge gate-static', `${v.count} ${v.count === 1 ? 'application' : 'applications'}`)
      );
      card.appendChild(head);

      const metaRow = createEl('div', 'resume-meta-row');
      for (const t of Array.from(v.tracks).sort()) {
        metaRow.appendChild(createEl('span', 'chip', t));
      }
      if (!v.tracks.size) metaRow.appendChild(createEl('span', 'chip', 'General Track'));
      card.appendChild(metaRow);

      const footer = createEl('div', 'resume-card-footer');
      footer.appendChild(createEl('span', 'card-desc tabular', `${v.submitted} submitted / interviewing`));
      footer.appendChild(createEl('span', 'chip', 'Static Snapshot'));
      card.appendChild(footer);

      listEl.appendChild(card);
    }
  }

  function renderDiscoverView() {
    const isLive = state.mode === 'local_live';
    const isDemo = Boolean(state.demoInfo && state.demoInfo.demo);
    const modePill = $('discover-mode-pill');
    const staticNotice = $('discover-static-notice');
    const liveWrap = $('discover-live-wrap');
    const boardInput = $('discover-board');
    const countPill = $('discover-count-pill');

    if (modePill) {
      if (isLive) {
        modePill.textContent = isDemo ? 'Demo Discovery Catalog' : 'Live Local ATS';
        modePill.className = 'pill pill-vault-unlocked tabular';
      } else {
        modePill.textContent = 'Static Mode';
        modePill.className = 'pill tabular';
      }
    }

    if (staticNotice) staticNotice.classList.toggle('hidden', isLive);
    if (liveWrap) liveWrap.classList.toggle('hidden', !isLive);
    if (boardInput) {
      boardInput.placeholder = isDemo ? 'helios-silicon' : 'anduril';
    }
    if (countPill) {
      countPill.textContent = String(state.discoverResults.length);
      countPill.classList.toggle('hidden', state.discoverResults.length === 0);
    }

    if (isLive) {
      renderDiscoverResults();
    }
  }

  function renderDiscoverResults() {
    const tbody = $('discover-tbody');
    if (!tbody) return;
    tbody.replaceChildren();

    if (!state.discoverResults.length) {
      const tr = document.createElement('tr');
      const td = createEl(
        'td',
        'empty-cell',
        state.discoverMode
          ? 'No roles matched that ATS board and keyword filter.'
          : 'Choose an ATS platform and board slug, then click Scan ATS Board.'
      );
      td.colSpan = 6;
      tr.appendChild(td);
      tbody.appendChild(tr);
      return;
    }

    for (const item of state.discoverResults) {
      if (!item || typeof item !== 'object') continue;
      const tr = document.createElement('tr');

      // Col 1: Company
      const tdCompany = document.createElement('td');
      tdCompany.appendChild(createEl('strong', '', item.company || 'Unknown'));
      if (item.company_slug) {
        const meta = createEl('div', 'role-meta');
        meta.appendChild(createEl('span', 'chip', item.company_slug));
        tdCompany.appendChild(meta);
      }
      tr.appendChild(tdCompany);

      // Col 2: Role + req_id + ATS + safe external link
      const tdRole = document.createElement('td');
      tdRole.appendChild(createEl('div', '', item.role || '—'));
      const roleMeta = createEl('div', 'role-meta');
      if (item.req_id) roleMeta.appendChild(createEl('span', 'chip', item.req_id));
      if (item.ats) roleMeta.appendChild(createEl('span', 'chip', item.ats));
      const href = safeUrl(item.url);
      if (href) {
        const link = createEl('a', 'link-a', 'Open Posting');
        link.href = href;
        link.target = '_blank';
        link.rel = 'noopener noreferrer';
        roleMeta.appendChild(link);
      }
      if (roleMeta.childNodes.length) tdRole.appendChild(roleMeta);
      tr.appendChild(tdRole);

      // Col 3: Location
      tr.appendChild(createEl('td', '', item.location || '—'));

      // Col 4: Engagement kind badge
      const tdKind = document.createElement('td');
      const isB2B = item.engagement_kind === 'contract_b2b';
      tdKind.appendChild(
        createEl('span', `kind-badge ${isB2B ? 'kind-b2b' : 'kind-w2'}`, isB2B ? 'ContractB2B' : 'W-2')
      );
      tr.appendChild(tdKind);

      // Col 5: Policy Guard badge + reason
      const tdPolicy = document.createElement('td');
      const policy = item.policy && typeof item.policy === 'object'
        ? item.policy
        : { allowed: false, decision: 'blocked_rolling_cap', reason: 'Policy status unavailable' };
      const decisionKey = String(policy.decision || (policy.allowed ? 'allowed' : 'blocked_rolling_cap'));
      const meta = POLICY_META[decisionKey] || (policy.allowed
        ? POLICY_META.allowed
        : { label: decisionKey, cls: 'policy-blocked_rolling_cap' });
      const badge = createEl('span', `policy-badge ${meta.cls}`, meta.label);
      if (policy.reason) badge.title = String(policy.reason);
      tdPolicy.appendChild(badge);
      if (policy.reason) {
        tdPolicy.appendChild(createEl('div', 'discover-reason', policy.reason));
      }
      tr.appendChild(tdPolicy);

      // Col 6: Inline Queue Role button
      const tdAction = createEl('td', 'col-action');
      const key = discoverItemKey(item);
      const isQueued = state.discoverQueuedKeys.has(key);
      const btn = document.createElement('button');
      btn.type = 'button';

      if (isQueued) {
        btn.className = 'btn btn-sm btn-queued';
        btn.textContent = 'Queued ✓';
        btn.disabled = true;
      } else if (policy.allowed === true) {
        btn.className = 'btn btn-primary btn-sm';
        btn.textContent = 'Queue Role';
        btn.addEventListener('click', () => queueDiscoveredRole(item, btn));
      } else {
        btn.className = 'btn btn-sm';
        btn.textContent = 'Queue Role';
        btn.disabled = true;
        btn.title = String(policy.reason || 'Blocked by policy guard');
      }
      tdAction.appendChild(btn);
      tr.appendChild(tdAction);

      tbody.appendChild(tr);
    }
  }

  function renderThreadComposer(threads) {
    const isLive = state.mode === 'local_live';
    const staticNote = $('thread-composer-static-note');
    const composer = $('thread-draft-composer');
    const selectedLabel = $('draft-selected-label');
    const saveBtn = $('draft-save-btn');

    if (!isLive) {
      if (staticNote) staticNote.classList.remove('hidden');
      if (composer) composer.classList.add('hidden');
      return;
    }

    if (staticNote) staticNote.classList.add('hidden');
    if (!composer) return;

    const list = Array.isArray(threads) ? threads : [];
    const selected = list.find((th) => (th.thread_id || th.threadId || '') === state.selectedThreadId);
    if (!selected) {
      composer.classList.add('hidden');
      return;
    }

    composer.classList.remove('hidden');
    const company = selected.company_slug || selected.companySlug || 'Company';
    const counterpart = selected.counterpart_label || selected.counterpartLabel || 'Recruiter';
    const channel = selected.channel || 'email';
    if (selectedLabel) {
      selectedLabel.textContent = `${company} · ${counterpart} (${channel})`;
    }
    if (saveBtn) saveBtn.disabled = false;
  }

  function renderThreadsView() {
    const listEl = $('live-threads-list');
    const countPill = $('threads-count-pill');
    const isLive = state.mode === 'local_live';
    const vaultData = state.vaultUnlockedData || {};
    const threads = isLive
      ? state.liveThreads
      : vaultData.recruiter_threads || vaultData.recruiterThreads || vaultData.threads || [];

    countPill.textContent = String(threads.length);
    countPill.classList.toggle('hidden', threads.length === 0);

    if (isLive) {
      const validIds = new Set(threads.map((th) => th.thread_id || th.threadId || '').filter(Boolean));
      if (!state.selectedThreadId || !validIds.has(state.selectedThreadId)) {
        const first = threads.find((th) => th.thread_id || th.threadId);
        state.selectedThreadId = first ? first.thread_id || first.threadId : '';
      }
    } else {
      state.selectedThreadId = '';
    }

    listEl.replaceChildren();

    if (!threads.length) {
      const emptyBox = createEl('div', 'vault-item');
      if (isLive) {
        emptyBox.appendChild(document.createTextNode('No recruiter threads in local SQLite yet. Run '));
        emptyBox.appendChild(createEl('code', '', 'hunt sync-gmail'));
        emptyBox.appendChild(document.createTextNode(' to reconcile Email and LinkedIn threads.'));
      } else {
        emptyBox.appendChild(document.createTextNode('Recruiter threads are private. Start '));
        emptyBox.appendChild(createEl('code', '', 'hunt serve'));
        emptyBox.appendChild(document.createTextNode(' locally or unlock your Encrypted Vault tab to view Email and LinkedIn threads.'));
      }
      listEl.appendChild(emptyBox);
      renderThreadComposer(threads);
      return;
    }

    for (const th of threads) {
      const threadId = th.thread_id || th.threadId || '';
      const company = th.company_slug || th.companySlug || 'Company';
      const counterpart = th.counterpart_label || th.counterpartLabel || 'Recruiter';
      const channel = th.channel || 'email';
      const msgs = Array.isArray(th.messages) ? th.messages : [];
      const isSelected = isLive && Boolean(threadId) && threadId === state.selectedThreadId;

      const card = createEl(
        'article',
        `vault-item thread-card${isLive && threadId ? ' is-selectable' : ''}${isSelected ? ' is-selected' : ''}`
      );

      if (isLive && threadId) {
        card.addEventListener('click', () => {
          if (state.selectedThreadId !== threadId) {
            state.selectedThreadId = threadId;
            saveUiState();
            renderThreadsView();
          }
        });
      }

      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', '', `${company} · ${counterpart}`));

      const headActions = createEl('div', 'thread-head-actions');
      headActions.appendChild(createEl('span', 'chip', channel));
      if (isLive && threadId) {
        const selectBtn = createEl(
          'button',
          `btn btn-sm${isSelected ? ' btn-primary' : ''}`,
          isSelected ? 'Selected for Draft' : 'Select Thread'
        );
        selectBtn.type = 'button';
        selectBtn.addEventListener('click', (e) => {
          e.stopPropagation();
          state.selectedThreadId = threadId;
          saveUiState();
          renderThreadsView();
          const bodyInput = $('draft-body');
          if (bodyInput) bodyInput.focus();
        });
        headActions.appendChild(selectBtn);
      }
      head.appendChild(headActions);
      card.appendChild(head);

      for (const m of msgs) {
        const approvalObj = m.approval_state || m.approvalState || {};
        const stRaw = typeof approvalObj === 'string' ? approvalObj : approvalObj.state || 'recorded';
        const stNorm = String(stRaw || 'recorded').toLowerCase();
        const isDraft = stNorm === 'draft';
        const msgId = m.id || '';

        const row = createEl('div', 'vault-msg vault-msg-row');
        const contentWrap = document.createElement('div');
        const metaLine = document.createElement('div');
        metaLine.appendChild(createEl('strong', '', m.direction || ''));

        const stateCls = ['draft', 'approved', 'sent'].includes(stNorm) ? `msg-state-${stNorm}` : 'msg-state-recorded';
        metaLine.appendChild(createEl('span', `msg-state-badge ${stateCls}`, stNorm.toUpperCase()));
        if (m.subject) {
          metaLine.appendChild(createEl('span', '', ` — ${m.subject}`));
        }
        contentWrap.appendChild(metaLine);
        contentWrap.appendChild(createEl('div', '', m.body || ''));
        row.appendChild(contentWrap);

        if (isLive && isDraft) {
          const approveBtn = createEl('button', 'btn btn-primary btn-sm approve-draft-btn', 'Approve Draft Reply');
          approveBtn.type = 'button';
          approveBtn.addEventListener('click', (e) => {
            e.stopPropagation();
            if (threadId) approveLiveDraft(threadId, msgId);
          });
          row.appendChild(approveBtn);
        }

        card.appendChild(row);
      }

      listEl.appendChild(card);
    }

    renderThreadComposer(threads);
  }

  function getPrepPacksList() {
    const isLive = state.mode === 'local_live';
    const vaultData = state.vaultUnlockedData || {};
    return isLive
      ? state.livePrepPacks
      : (vaultData.interview_packs || vaultData.interviewPacks || []).map((p) => ({
          opportunity_id: p.opportunity_id || p.opportunityId || '',
          pack: p,
          markdown: p.markdown || '',
          generated_at: p.generated_at || '',
        }));
  }

  function findActivePrepEntry(packs) {
    if (!Array.isArray(packs) || !packs.length) return null;
    const selId = state.selectedPrepOpportunityId;
    if (selId) {
      const match = packs.find((entry) => {
        const eid = entry?.opportunity_id || entry?.opportunity?.id || entry?.pack?.opportunity_id || entry?.pack?.opportunityId || '';
        return eid === selId;
      });
      if (match) return match;
    }
    return packs[0];
  }

  function populatePrepOpportunitySelect() {
    const select = $('prep-opportunity-select');
    if (!select) return;

    const priority = {
      interview: 0,
      submitted: 1,
      ready_to_submit: 2,
      action_needed: 3,
      queued: 4,
      already_applied_prior: 5,
      declined: 6,
      closed: 7,
    };

    const candidates = state.applications
      .filter((a) => a && a.id)
      .slice()
      .sort((a, b) => {
        const pa = priority[a.status] ?? 99;
        const pb = priority[b.status] ?? 99;
        if (pa !== pb) return pa - pb;
        return String(a.company || '').localeCompare(String(b.company || '')) || String(a.role || '').localeCompare(String(b.role || ''));
      });

    const seen = new Set(candidates.map((c) => c.id));
    for (const entry of state.livePrepPacks) {
      const eid = entry?.opportunity_id || entry?.opportunity?.id || '';
      if (eid && !seen.has(eid)) {
        seen.add(eid);
        candidates.unshift({
          id: eid,
          company: entry.opportunity?.company || entry.pack?.company_slug || eid,
          role: entry.opportunity?.role || '',
          status: 'interview',
          resume: entry.opportunity?.resume || entry.pack?.resume_artifact || '',
        });
      }
    }

    select.replaceChildren();
    if (!candidates.length) {
      const opt = createEl('option', '', 'No opportunities loaded yet');
      opt.value = '';
      select.appendChild(opt);
      state.selectedPrepOpportunityId = '';
      return;
    }

    for (const opp of candidates) {
      const stLabel = (STATUS_META[opp.status]?.label || opp.status || 'Queued').toUpperCase();
      const labelParts = [`[${stLabel}]`, opp.company || opp.id];
      if (opp.role) labelParts.push(`— ${opp.role}`);
      if (opp.resume) labelParts.push(`(${opp.resume})`);
      const opt = createEl('option', '', labelParts.join(' '));
      opt.value = opp.id;
      select.appendChild(opt);
    }

    if (!state.selectedPrepOpportunityId || !seen.has(state.selectedPrepOpportunityId)) {
      state.selectedPrepOpportunityId = candidates[0].id;
    }
    select.value = state.selectedPrepOpportunityId;
  }

  function renderPrepView() {
    const listEl = $('live-prep-list');
    const countPill = $('prep-count-pill');
    const genBtn = $('prep-generate-btn');
    const exportBtn = $('prep-export-md-btn');
    const staticNote = $('prep-static-note');
    const isLive = state.mode === 'local_live';
    const packs = getPrepPacksList();

    populatePrepOpportunitySelect();
    renderPrepStudio();

    if (staticNote) staticNote.classList.toggle('hidden', isLive);
    if (genBtn) {
      const hasOpp = Boolean($('prep-opportunity-select')?.value);
      genBtn.disabled = !isLive || !hasOpp;
      genBtn.title = isLive
        ? 'Generate a fact-checked interview prep pack bound to this opportunity'
        : 'Live prep pack generation requires hunt serve or hunt demo locally';
    }

    const activePack = findActivePrepEntry(packs);
    if (exportBtn) {
      exportBtn.disabled = !activePack;
    }

    countPill.textContent = String(packs.length);
    countPill.classList.toggle('hidden', packs.length === 0);

    listEl.replaceChildren();

    if (!packs.length) {
      const empty = createEl('div', 'vault-item');
      if (isLive) {
        empty.textContent = 'No interview prep packs generated yet. Select an opportunity above and click Generate Fact-Checked Prep Pack.';
      } else {
        empty.appendChild(document.createTextNode('Interview prep packs are available in local live mode ('));
        empty.appendChild(createEl('code', '', 'hunt serve'));
        empty.appendChild(document.createTextNode(') or after unlocking your Encrypted Vault.'));
      }
      listEl.appendChild(empty);
      return;
    }

    for (const entry of packs) {
      const pk = entry.pack || entry || {};
      const opp = entry.opportunity || {};
      const topics = Array.isArray(pk.prep_topics || pk.prepTopics) ? pk.prep_topics || pk.prepTopics : [];
      const md = entry.markdown || '';
      const titleCompany = opp.company || pk.company_slug || pk.companySlug || 'Opportunity';
      const titleRole = opp.role || pk.opportunity_id || pk.opportunityId || entry.opportunity_id || '';
      const resumeArt = opp.resume || pk.resume_artifact || pk.resumeArtifact || '';

      const card = createEl('article', 'vault-item');
      const head = createEl('div', 'vault-item-head');
      head.appendChild(createEl('span', '', `${titleCompany}${titleRole ? ` — ${titleRole}` : ''}`));

      const actions = createEl('div', 'prep-card-actions');
      if (resumeArt) actions.appendChild(createEl('span', 'chip', resumeArt));
      if (opp.track) actions.appendChild(createEl('span', 'chip', opp.track));
      if (entry.generated_at) actions.appendChild(createEl('span', 'chip', String(entry.generated_at).slice(0, 16).replace('T', ' ')));

      const dlBtn = createEl('button', 'btn btn-sm', 'Download .md');
      dlBtn.type = 'button';
      dlBtn.addEventListener('click', () => downloadPrepMarkdown(entry));
      actions.appendChild(dlBtn);

      head.appendChild(actions);
      card.appendChild(head);

      const jdSummary = pk.jd_summary || pk.jdSummary || '';
      if (jdSummary) {
        card.appendChild(createEl('div', '', jdSummary));
      }

      const brief = pk.company_brief || pk.companyBrief || '';
      if (brief) {
        card.appendChild(createEl('div', 'vault-msg', brief));
      }

      if (topics.length) {
        const topicsWrap = createEl('div', 'vault-msg role-meta');
        for (const topic of topics) {
          topicsWrap.appendChild(createEl('span', 'chip', topic));
        }
        card.appendChild(topicsWrap);
      }

      if (md) {
        card.appendChild(createEl('pre', 'prep-markdown', md));
      }

      listEl.appendChild(card);
    }
  }

  function renderHeaderAndKpis() {
    $('campaign-subtitle').textContent = state.meta.campaignName;
    const updatedEl = $('last-updated');
    const rawUpdated = state.meta.updatedAt || state.stats?.totals?.todayDate || '';
    if (updatedEl) {
      updatedEl.textContent = rawUpdated
        ? `Updated ${formatLocalTimestamp(rawUpdated)}`
        : 'Local Snapshot';
      updatedEl.title = rawUpdated ? `Last synced: ${rawUpdated}` : 'Local Snapshot';
    }

    const t = state.stats.totals;
    $('footer-meta').textContent = `${t.all} records · ${t.uniqueCompaniesTotal} companies`;

    const k = state.charts.kpis;
    $('kpi-submitted').textContent = String(k.submitted);
    $('kpi-submitted-pct').textContent = `${k.pipelinePct}% of pipeline`;
    $('kpi-submitted-sub').textContent = `${k.uniqueCompaniesSubmitted} unique companies (${k.uniqueCompaniesTotal} total)`;
    const topbarPill = $('topbar-campaign-pill');
    if (topbarPill) {
      topbarPill.textContent = `${k.submitted} submitted`;
      topbarPill.classList.remove('hidden');
    }

    const ivPill = $('kpi-interview-pill');
    ivPill.textContent = `★ Interviews: ${k.interviews}`;
    ivPill.classList.toggle('hidden', k.interviews <= 0);

    $('kpi-goal-date').textContent = k.todayDate || '—';
    $('kpi-today').textContent = String(k.submittedToday);
    $('kpi-goal-denom').textContent = `/ ${k.dailyGoal}`;
    $('kpi-goal-bar').style.width = `${k.goalPct}%`;
    $('kpi-goal-sub').textContent = `${k.goalPct}% of daily target · ${k.goalRemaining} remaining`;

    const r = 20;
    const circ = 2 * Math.PI * r;
    const off = circ * (1 - k.goalPct / 100);
    $('kpi-goal-ring').innerHTML = `
      <svg viewBox="0 0 50 50" width="50" height="50">
        <circle cx="25" cy="25" r="${r}" fill="none" stroke="var(--surface-alt)" stroke-width="5"/>
        <circle cx="25" cy="25" r="${r}" fill="none" stroke="var(--c-cyan)" stroke-width="5"
          stroke-linecap="round" stroke-dasharray="${circ.toFixed(1)}" stroke-dashoffset="${off.toFixed(1)}"
          transform="rotate(-90 25 25)"/>
        <text x="25" y="28.5" text-anchor="middle" fill="var(--text)" font-family="var(--font-mono)" font-size="10.5" font-weight="700">${k.goalPct}%</text>
      </svg>`;

    $('kpi-action').textContent = String(k.readyToSubmit + k.actionNeeded);
    $('kpi-action-sub').textContent = `${k.readyToSubmit} ready · ${k.actionNeeded} action needed`;
    $('kpi-kind-split').textContent = `${k.fullTime} / ${k.contractB2b}`;
    $('kpi-kind-sub').textContent = `${k.fullTime} W-2 Full-Time · ${k.contractB2b} B2B Contracts`;
    $('kpi-queued').textContent = String(k.queued);
  }

  function selectChartFilter(key, val) {
    state.filters[key] = state.filters[key] === val ? '' : val;
    state.page = 1;
    switchTab('ledger');
    renderAll();
  }

  function renderCharts() {
    const charts = state.charts;
    renderVelocityChart(charts.velocity, charts.kpis.dailyGoal);
    renderFunnelChart(charts.funnel);
    renderStackedBarChart({
      container: $('chart-tracks'),
      legendEl: $('legend-tracks'),
      rows: charts.tracks,
      segments: [
        { label: 'Submitted', color: 'var(--c-submitted)' },
        { label: 'Queued / Active', color: 'var(--c-queued)' },
      ],
      labelWidth: 162,
      selected: state.filters.track,
      onSelect: (val) => selectChartFilter('track', val),
    });
    renderStackedBarChart({
      container: $('chart-ats'),
      legendEl: $('legend-ats'),
      rows: charts.ats,
      segments: [
        { label: 'Auto-Submitted', color: 'var(--c-submitted)' },
        { label: '1-Click / User', color: 'var(--c-ready)' },
        { label: 'Manual / Queued', color: 'var(--c-queued)' },
      ],
      labelWidth: 118,
      mono: true,
      selected: state.filters.ats,
      onSelect: (val) => selectChartFilter('ats', val),
    });
    renderStackedBarChart({
      container: $('chart-companies'),
      legendEl: $('legend-companies'),
      rows: charts.companies,
      segments: [
        { label: 'Interview', color: 'var(--c-interview)' },
        { label: 'Submitted', color: 'var(--c-submitted)' },
        { label: 'Prior', color: 'var(--c-prior)' },
        { label: 'Ready/Action', color: 'var(--c-ready)' },
        { label: 'Queued', color: 'var(--c-queued)' },
      ],
      labelWidth: 150,
      selected: state.filters.company,
      onSelect: (val) => selectChartFilter('company', val),
    });
  }

  function renderVelocityChart(velocity, goal) {
    const box = $('chart-velocity');
    const data = velocity.days;
    $('legend-velocity').innerHTML = `
      <span class="legend-item"><span class="legend-swatch" style="background:var(--c-submitted)"></span>Daily</span>
      <span class="legend-item"><span class="legend-swatch" style="background:var(--c-cyan)"></span>Cumulative</span>
      <span class="legend-item"><span class="legend-swatch" style="background:var(--c-ready)"></span>Goal (${goal})</span>
    `;
    if (!data.length) {
      box.innerHTML = '<div class="chart-empty">No dated submissions recorded yet.</div>';
      return;
    }

    const W = 640;
    const H = 220;
    const pad = { top: 24, right: 48, bottom: 32, left: 40 };
    const plotW = W - pad.left - pad.right;
    const plotH = H - pad.top - pad.bottom;
    const step = plotW / data.length;
    const barW = Math.min(48, Math.max(16, step * 0.45));
    const goalY = pad.top + plotH - velocity.goalFraction * plotH;

    let bars = '';
    const pts = [];
    data.forEach((d, i) => {
      const cx = pad.left + step * i + step / 2;
      const bh = Math.max(3, d.barFraction * plotH);
      const by = pad.top + plotH - bh;
      const cy = pad.top + plotH - d.cumulativeFraction * plotH;
      pts.push([cx, cy]);
      bars += `
        <g class="vel-col" data-idx="${i}">
          <rect x="${(cx - barW / 2).toFixed(1)}" y="${by.toFixed(1)}" width="${barW.toFixed(1)}" height="${bh.toFixed(1)}" rx="4" fill="var(--c-submitted)" opacity="0.88"/>
          <text x="${cx.toFixed(1)}" y="${(by - 5).toFixed(1)}" text-anchor="middle" class="svg-val">${d.submitted}</text>
          <circle cx="${cx.toFixed(1)}" cy="${cy.toFixed(1)}" r="4" fill="var(--surface)" stroke="var(--c-cyan)" stroke-width="2"/>
          <text x="${cx.toFixed(1)}" y="${H - 10}" text-anchor="middle" class="svg-axis">${esc(d.date.slice(5))}</text>
        </g>`;
    });

    const line = pts.map((p, i) => `${i === 0 ? 'M' : 'L'} ${p[0].toFixed(1)} ${p[1].toFixed(1)}`).join(' ');
    box.innerHTML = `
      <svg viewBox="0 0 ${W} ${H}" role="img" aria-label="Daily velocity chart">
        <line x1="${pad.left}" y1="${goalY.toFixed(1)}" x2="${W - pad.right}" y2="${goalY.toFixed(1)}" stroke="var(--c-ready)" stroke-width="1.3" stroke-dasharray="4 4"/>
        ${pts.length > 1 ? `<path d="${line}" fill="none" stroke="var(--c-cyan)" stroke-width="2.2"/>` : ''}
        ${bars}
      </svg>`;

    box.querySelectorAll('.vel-col').forEach((g) => {
      const d = data[Number(g.getAttribute('data-idx'))];
      if (!d) return;
      bindTooltip(g, () => `<strong>${esc(d.date)}</strong><br>Daily: ${d.submitted}<br>Cumulative: ${d.cumulative}`);
    });
  }

  const FUNNEL_STAGE_META = {
    queued: { label: 'Queued', color: 'var(--c-queued)' },
    ready: { label: 'Ready', color: 'var(--c-ready)' },
    submitted: { label: 'Submitted', color: 'var(--c-submitted)' },
    interview: { label: 'Interview', color: 'var(--c-interview)' },
    offer: { label: 'Offer', color: 'var(--c-cyan)' },
  };

  function renderFunnelChart(funnel) {
    const W = 480;
    const rowH = 34;
    const H = 16 + rowH * funnel.length;
    const barX = 96;
    const plotW = W - barX - 54;

    const svgRows = funnel
      .map((s, idx) => {
        const meta = FUNNEL_STAGE_META[s.stage];
        const y = 10 + idx * rowH;
        const w = s.value > 0 ? Math.max(6, s.fraction * plotW) : 0;
        return `
          <g>
            <text x="${barX - 10}" y="${y + 15}" text-anchor="end" class="svg-label">${esc(meta.label)}</text>
            <rect x="${barX}" y="${y + 2}" width="${plotW}" height="18" rx="4" fill="var(--surface-alt)"/>
            ${w > 0 ? `<rect x="${barX}" y="${y + 2}" width="${w.toFixed(1)}" height="18" rx="4" fill="${meta.color}"/>` : ''}
            <text x="${barX + plotW + 8}" y="${y + 15}" class="svg-val">${s.value}</text>
          </g>`;
      })
      .join('');

    $('chart-funnel').innerHTML = `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="Conversion funnel">${svgRows}</svg>`;
  }

  // `rows` are `StackedRow`s: segment i of every row is drawn with `segments[i]`.
  function renderStackedBarChart({ container, legendEl, rows, segments, labelWidth, mono, selected, onSelect }) {
    if (legendEl) {
      legendEl.innerHTML = segments
        .map((s) => `<span class="legend-item"><span class="legend-swatch" style="background:${s.color}"></span>${esc(s.label)}</span>`)
        .join('');
    }
    if (!rows.length) {
      container.innerHTML = '<div class="chart-empty">No data available.</div>';
      return;
    }

    const W = 620;
    const rowH = 26;
    const H = 12 + rows.length * rowH;
    const plotW = W - labelWidth - 52;

    const body = rows
      .map((row, idx) => {
        const y = 6 + idx * rowH;
        let cx = labelWidth;
        let segs = '';
        row.segments.forEach((seg, i) => {
          if (seg.value <= 0) return;
          const w = Math.max(2, seg.fraction * plotW);
          segs += `<rect x="${cx.toFixed(1)}" y="${y + 6}" width="${w.toFixed(1)}" height="13" rx="2.5" fill="${segments[i].color}"/>`;
          cx += w + 1;
        });
        const isSel = selected && selected === row.label;
        return `
          <g class="svg-row ${isSel ? 'is-selected' : ''}" data-idx="${idx}">
            <rect class="svg-row-bg" x="0" y="${y}" width="${W}" height="${rowH - 2}" rx="5" fill="transparent"/>
            <text x="${labelWidth - 8}" y="${y + 16}" text-anchor="end" class="${mono ? 'svg-label-mono' : 'svg-label'}">${esc(truncate(row.label, 22))}</text>
            <rect x="${labelWidth}" y="${y + 6}" width="${plotW}" height="13" rx="3" fill="var(--surface-alt)" opacity="0.6"/>
            ${segs}
            <text x="${Math.min(W - 6, cx + 6).toFixed(1)}" y="${y + 16}" class="svg-val">${row.total}</text>
          </g>`;
      })
      .join('');

    container.innerHTML = `<svg viewBox="0 0 ${W} ${H}" role="img">${body}</svg>`;
    container.querySelectorAll('.svg-row').forEach((g) => {
      const row = rows[Number(g.getAttribute('data-idx'))];
      if (!row) return;
      bindTooltip(g, () => {
        const lines = row.segments
          .map((seg, i) => (seg.value > 0 ? `${esc(segments[i].label)}: ${seg.value}` : ''))
          .filter(Boolean);
        return `<strong>${esc(row.label)} (${row.total})</strong><br>${lines.join('<br>')}`;
      });
      g.addEventListener('click', () => onSelect(row.label));
    });
  }

  // --- Ledger & Contracts --------------------------------------------------
  function populateDropdowns(options) {
    const fill = (id, label, items) => {
      const sel = $(id);
      if (!sel) return;
      const desired = ['', ...items];
      const existing = Array.from(sel.options).map((o) => o.value);
      if (existing.length === desired.length && existing.every((v, i) => v === desired[i])) {
        return;
      }
      const prevVal = sel.value;
      sel.replaceChildren();
      const first = createEl('option', '', label);
      first.value = '';
      sel.appendChild(first);
      for (const v of items) {
        const opt = createEl('option', '', v);
        opt.value = v;
        sel.appendChild(opt);
      }
      if (desired.includes(prevVal)) sel.value = prevVal;
    };
    fill('filter-track', 'All Tracks', options.tracks);
    fill('filter-ats', 'All ATS', options.ats);
    fill('filter-company', 'All Companies', options.companies);
  }

  // --- JS fallback for `LedgerView` (used only when the Rust WASM engine is unavailable) ---
  function ledgerViewFallback() {
    const f = state.filters;
    const q = f.search.trim().toLowerCase();
    const rows = state.applications.filter((a) => {
      if (f.status === 'action_group') {
        if (a.status !== 'ready_to_submit' && a.status !== 'action_needed') return false;
      } else if (f.status !== 'all' && a.status !== f.status) {
        return false;
      }
      if (f.track && a.track !== f.track) return false;
      if (f.ats && a.ats !== f.ats) return false;
      if (f.company && a.company !== f.company) return false;
      if (q) {
        const blob = [a.company, a.role, a.reqId, a.location, a.resume, a.notes, a.wave, a.ats, a.track].join(' ').toLowerCase();
        if (!blob.includes(q)) return false;
      }
      return true;
    });
    const { key, dir } = state.sort;
    const mult = dir === 'asc' ? 1 : -1;
    const rank = (app) => STATUS_META[app.status]?.order ?? 99;
    rows.sort((a, b) => {
      if (key === 'status') return (rank(a) - rank(b)) * mult;
      if (key === 'appliedDate') {
        const da = a.appliedDate || '';
        const db = b.appliedDate || '';
        if (da !== db) {
          if (!da) return 1;
          if (!db) return -1;
          return da.localeCompare(db) * mult;
        }
        return rank(a) - rank(b);
      }
      return String(a[key] ?? '').toLowerCase().localeCompare(String(b[key] ?? '').toLowerCase()) * mult;
    });
    const totalPages = Math.max(1, Math.ceil(rows.length / PAGE_SIZE));
    const page = Math.min(Math.max(1, state.page), totalPages);
    const start = state.showAll ? 0 : (page - 1) * PAGE_SIZE;
    const end = state.showAll ? rows.length : Math.min(rows.length, start + PAGE_SIZE);
    const distinct = (field) => Array.from(new Set(state.applications.map((a) => a[field]).filter(Boolean))).sort();
    return {
      rows,
      total: state.applications.length,
      page,
      totalPages,
      start,
      end,
      hasFilters: Boolean(q || f.status !== 'all' || f.track || f.ats || f.company),
      options: { tracks: distinct('track'), ats: distinct('ats'), companies: distinct('company') },
    };
  }

  function renderLedger() {
    const isLive = state.mode === 'local_live';
    const counts = state.stats.statusCounts;
    const pills = [{ k: 'all', label: 'All', count: state.applications.length }].concat(
      STATUS_ORDER
        .filter((k) => (counts[k] || 0) > 0 || state.filters.status === k || !['offer', 'withdrawn'].includes(k))
        .map((k) => ({ k, label: STATUS_META[k].label, count: counts[k] || 0 }))
    );

    const pillsEl = $('status-pills');
    pillsEl.replaceChildren();
    for (const p of pills) {
      const btn = createEl(
        'button',
        `status-pill-btn${state.filters.status === p.k ? ' is-active' : ''}`
      );
      btn.type = 'button';
      btn.appendChild(document.createTextNode(`${p.label} `));
      btn.appendChild(createEl('span', 'tabular', String(p.count)));
      btn.addEventListener('click', () => {
        state.filters.status = p.k;
        state.page = 1;
        saveUiState();
        renderAll();
      });
      pillsEl.appendChild(btn);
    }

    const view = computeLedgerView();
    populateDropdowns(view.options);
    $('filter-track').value = state.filters.track;
    $('filter-ats').value = state.filters.ats;
    $('filter-company').value = state.filters.company;

    const editColTh = $('ledger-col-edit');
    if (editColTh) editColTh.classList.toggle('hidden', !isLive);
    if (!isLive) {
      state.editingAppId = '';
      const editorPanel = $('app-editor-panel');
      if (editorPanel) editorPanel.classList.add('hidden');
    }

    const { rows, start, end } = view;
    state.page = view.page;
    const active = view.hasFilters;
    $('clear-filters-btn').classList.toggle('hidden', !active);
    $('active-filter-chip').classList.toggle('hidden', !active);
    if (active) $('active-filter-label').textContent = `Filtered (${rows.length})`;
    $('ledger-subtitle').textContent = `${rows.length} of ${state.applications.length} tracked applications`;

    document.querySelectorAll('#ledger-table thead th[data-sort]').forEach((th) => {
      const k = th.getAttribute('data-sort');
      const on = state.sort.key === k;
      th.classList.toggle('is-sorted', on);
      const ind = th.querySelector('.sort-ind');
      if (ind) ind.textContent = on ? (state.sort.dir === 'asc' ? '▲' : '▼') : '';
    });

    const totalPages = view.totalPages;
    const slice = rows.slice(start, end);

    const tbody = $('ledger-tbody');
    tbody.replaceChildren();
    const colCount = isLive ? 10 : 9;

    if (!slice.length) {
      const tr = document.createElement('tr');
      const td = createEl('td', 'empty-cell', 'No matching applications.');
      td.colSpan = colCount;
      tr.appendChild(td);
      tbody.appendChild(tr);
    } else {
      for (const a of slice) {
        const tr = document.createElement('tr');
        if (isLive && a.id && a.id === state.editingAppId) {
          tr.classList.add('is-editing');
        }

        // 1. Date
        tr.appendChild(createEl('td', 'tabular col-date', a.appliedDate || '—'));

        // 2. Company
        const tdCompany = document.createElement('td');
        const companyBtn = createEl('button', 'company-btn', a.company || '—');
        companyBtn.type = 'button';
        companyBtn.addEventListener('click', () => {
          const co = a.company || '';
          state.filters.company = state.filters.company === co ? '' : co;
          state.page = 1;
          saveUiState();
          renderAll();
        });
        tdCompany.appendChild(companyBtn);
        tr.appendChild(tdCompany);

        // 3. Role & Req ID (plus compact ATS/Resume sub-chips below 1360px & Notes indicator)
        const tdRole = document.createElement('td');
        tdRole.appendChild(createEl('div', '', a.role || '—'));
        const shortRes = (a.resume || '').replace(/^resume-/, '').replace(/\.pdf$/i, '');
        const hasNotes = Boolean(a.notes && String(a.notes).trim());
        if (a.reqId || a.compensation || a.ats || shortRes || hasNotes) {
          const meta = createEl('div', 'role-meta');
          if (a.reqId) meta.appendChild(createEl('span', 'chip', a.reqId));
          if (a.compensation) meta.appendChild(createEl('span', 'chip', a.compensation));
          if (a.ats) meta.appendChild(createEl('span', 'chip ledger-inline-chip', a.ats));
          if (shortRes) {
            const rChip = createEl('span', 'chip ledger-inline-chip', truncate(shortRes, 18));
            rChip.title = String(a.resume || '');
            meta.appendChild(rChip);
          }
          if (hasNotes) {
            const nChip = createEl('span', 'chip', 'Notes');
            nChip.title = String(a.notes);
            meta.appendChild(nChip);
          }
          tdRole.appendChild(meta);
        }
        tr.appendChild(tdRole);

        // 4. Track
        tr.appendChild(createEl('td', '', a.track || '—'));

        // 5. ATS
        const tdAts = createEl('td', 'col-ats');
        tdAts.appendChild(createEl('span', 'chip', a.ats || '—'));
        tr.appendChild(tdAts);

        // 6. Location
        const tdLoc = document.createElement('td');
        tdLoc.appendChild(createEl('div', '', a.location || '—'));
        if (a.remoteEligible) {
          tdLoc.appendChild(createEl('span', 'remote-badge', 'Remote'));
        }
        tr.appendChild(tdLoc);

        // 7. Resume
        const tdRes = createEl('td', 'col-resume');
        if (shortRes) {
          const chip = createEl('span', 'chip', truncate(shortRes, 20));
          chip.title = String(a.resume || '');
          tdRes.appendChild(chip);
        } else {
          tdRes.textContent = '—';
        }
        tr.appendChild(tdRes);

        // 8. Status
        const tdStatus = document.createElement('td');
        const stKey = STATUS_META[a.status] ? a.status : 'queued';
        const stLabel = STATUS_META[a.status]?.label || a.status || 'Queued';
        tdStatus.appendChild(createEl('span', `status-badge status-${stKey}`, stLabel));
        tr.appendChild(tdStatus);

        // 9. Link
        const tdLink = document.createElement('td');
        tdLink.style.textAlign = 'center';
        const href = safeUrl(a.url);
        if (href) {
          const link = createEl('a', 'link-a', 'Open');
          link.href = href;
          link.target = '_blank';
          link.rel = 'noopener noreferrer';
          tdLink.appendChild(link);
        } else {
          tdLink.textContent = '—';
        }
        tr.appendChild(tdLink);

        // 10. Inline Edit button (Live Local / Demo mode only)
        if (isLive) {
          const tdEdit = createEl('td', 'col-action');
          const editBtn = createEl('button', 'btn btn-sm', 'Edit');
          editBtn.type = 'button';
          if (a.id) {
            editBtn.addEventListener('click', () => openAppEditor(a));
          } else {
            editBtn.disabled = true;
          }
          tdEdit.appendChild(editBtn);
          tr.appendChild(tdEdit);
        }

        tbody.appendChild(tr);
      }
    }

    $('ledger-summary').textContent = rows.length ? `Showing ${start + 1}–${end} of ${rows.length}` : 'Showing 0';
    $('page-info').textContent = state.showAll ? 'All rows' : `Page ${state.page} / ${totalPages}`;
    $('page-prev').disabled = state.showAll || state.page <= 1;
    $('page-next').disabled = state.showAll || state.page >= totalPages;
    $('toggle-show-all').textContent = state.showAll ? 'Paginate' : `Show All (${rows.length})`;
  }

  function renderContracts() {
    const contracts = Array.isArray(state.liveContracts)
      ? state.liveContracts.map((c) => ({
          company: c.company_name || c.company || '',
          role: c.role || '',
          kind: c.kind || {},
          compensation: c.compensation || '',
          notes: c.notes || '',
          location: c.location || '',
          url: c.url || '',
        }))
      : state.applications.filter(isContractB2B);
    const w2Count = Math.max(0, state.applications.length - contracts.length);
    $('contracts-summary').innerHTML = `
      <span class="pill tabular">W-2 Full-Time: ${w2Count}</span>
      <span class="pill tabular">B2B Contracts: ${contracts.length}</span>
    `;
    const listEl = $('contracts-list');
    if (!contracts.length) {
      listEl.innerHTML =
        '<div class="contract-item"><h3>No ContractB2B opportunities in this snapshot</h3><p class="card-desc">Add B2B consulting records via <code>hunt-store</code> / <code>hunt contracts</code> to track billing entity, rate range, engagement model, and SOW stage here.</p></div>';
      return;
    }

    listEl.innerHTML = contracts
      .map((c) => {
        const k = c.kind || {};
        const href = safeUrl(c.url);
        return `
          <article class="contract-item">
            <h3>${esc(c.company)} — ${esc(c.role)}</h3>
            <div class="role-meta">
              <span class="chip">${esc(k.billing_entity || 'Dabney.moe')}</span>
              <span class="chip">${esc(k.rate_range || c.compensation || 'Unlisted')}</span>
              <span class="chip">${esc(k.engagement_model || 'contract')}</span>
              <span class="chip">${esc(k.sow_stage || 'lead')}</span>
            </div>
            <p class="card-desc">${esc(c.notes || c.location || '')}</p>
            ${href ? `<a class="link-a" href="${esc(href)}" target="_blank" rel="noopener noreferrer">Open Opportunity &rarr;</a>` : ''}
          </article>`;
      })
      .join('');
  }

  // --- CSV Export & Navigation ---------------------------------------------
  function csvCell(v) {
    const s = String(v ?? '');
    return /[",\n\r]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
  }

  function exportCsv() {
    const { rows } = computeLedgerView();
    const cols = ['appliedDate', 'company', 'role', 'reqId', 'track', 'ats', 'location', 'remoteEligible', 'compensation', 'resume', 'status', 'url', 'notes'];
    const csv = [cols.join(','), ...rows.map((r) => cols.map((c) => csvCell(r[c])).join(','))].join('\n') + '\n';
    const blob = new Blob([csv], { type: 'text/csv;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `huntos-applications-${new Date().toISOString().slice(0, 10)}.csv`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  function exportJson() {
    const { rows } = computeLedgerView();
    const payload = {
      exportedAt: new Date().toISOString(),
      mode: state.mode,
      totalFiltered: rows.length,
      filters: { ...state.filters },
      applications: rows.map((r) => ({
        id: r.id || '',
        appliedDate: r.appliedDate || '',
        company: r.company || '',
        role: r.role || '',
        reqId: r.reqId || '',
        track: r.track || '',
        ats: r.ats || '',
        location: r.location || '',
        remoteEligible: Boolean(r.remoteEligible),
        compensation: r.compensation || '',
        resume: r.resume || '',
        status: r.status || 'queued',
        url: safeUrl(r.url),
        notes: r.notes || '',
        kind: r.kind || null,
      })),
    };
    const json = `${JSON.stringify(payload, null, 2)}\n`;
    const blob = new Blob([json], { type: 'application/json;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `huntos-applications-${new Date().toISOString().slice(0, 10)}.json`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  function switchTab(tab, opts) {
    const nextTab = VALID_TAB_SET.has(tab) ? tab : 'overview';
    state.activeTab = nextTab;
    document.querySelectorAll('.nav-tab').forEach((btn) => {
      const on = btn.getAttribute('data-tab') === nextTab;
      btn.classList.toggle('is-active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
    });
    document.querySelectorAll('.mobile-nav-btn[data-mobile-tab]').forEach((btn) => {
      const on = btn.getAttribute('data-mobile-tab') === nextTab;
      btn.classList.toggle('is-active', on);
      if (on) btn.setAttribute('aria-current', 'page');
      else btn.removeAttribute('aria-current');
    });
    for (const key of VALID_TABS) {
      const panel = $(`panel-${key}`);
      if (panel) panel.classList.toggle('hidden', key !== nextTab);
    }
    const crumb = $('active-section-breadcrumb');
    if (crumb) {
      crumb.textContent = TAB_BREADCRUMBS[nextTab] || nextTab;
    }
    closeMobileDrawer();
    if (!opts || !opts.preserveScroll) {
      window.scrollTo({ top: 0, behavior: 'instant' });
    }
    if (nextTab === 'browser') {
      loadBrowserScripts();
      scheduleBrowserViewport();
    } else {
      postBrowserViewport(false);
    }
    if (nextTab === 'vault' && state.mode === 'local_live') {
      ensureLiveVaultEnvelopeLoaded();
    }
    if (nextTab === 'workstyle') {
      wsaActivate();
    }
    if (nextTab === 'fundraising') {
      if (state.mode === 'local_live') fetchFundraising();
      else renderFundraisingView();
    }
    if (nextTab === 'swarm') {
      const chatLog = $('swarm-chat-log');
      if (chatLog) {
        requestAnimationFrame(() => { chatLog.scrollTop = chatLog.scrollHeight; });
      }
    }
    if (!opts || !opts.skipHistory) {
      syncUrlHash(nextTab, true);
    }
    if (!opts || !opts.skipSave) {
      saveUiState();
    }
  }

  function clearFilters() {
    state.filters = { search: '', status: 'all', track: '', ats: '', company: '' };
    $('search-input').value = '';
    state.page = 1;
    saveUiState();
    renderAll();
  }

  function bindEvents() {
    $('theme-toggle').addEventListener('click', () => {
      const cur = document.documentElement.getAttribute('data-theme') === 'light' ? 'light' : 'dark';
      const next = cur === 'dark' ? 'light' : 'dark';
      document.documentElement.setAttribute('data-theme', next);
      updateThemeToggleUi();
      try { localStorage.setItem(THEME_KEY, next); } catch (_) {}
    });

    document.querySelectorAll('.nav-tab').forEach((btn) => {
      btn.addEventListener('click', () => switchTab(btn.getAttribute('data-tab') || 'overview'));
    });

    bindBrowserEvents();

    $('export-csv-btn').addEventListener('click', exportCsv);
    $('export-csv-ledger').addEventListener('click', exportCsv);
    $('ledger-export-csv-btn').addEventListener('click', exportCsv);
    $('ledger-export-json-btn').addEventListener('click', exportJson);
    $('clear-filters-btn').addEventListener('click', clearFilters);
    $('active-filter-chip').addEventListener('click', clearFilters);

    $('app-edit-form').addEventListener('submit', (e) => {
      e.preventDefault();
      saveApplicationEdit();
    });
    $('app-edit-cancel-btn').addEventListener('click', closeAppEditor);

    $('search-input').addEventListener('input', (e) => {
      state.filters.search = e.target.value;
      state.page = 1;
      scheduleSaveUiState();
      renderLedger();
    });
    $('filter-track').addEventListener('change', (e) => { state.filters.track = e.target.value; state.page = 1; saveUiState(); renderAll(); });
    $('filter-ats').addEventListener('change', (e) => { state.filters.ats = e.target.value; state.page = 1; saveUiState(); renderAll(); });
    $('filter-company').addEventListener('change', (e) => { state.filters.company = e.target.value; state.page = 1; saveUiState(); renderAll(); });

    $('page-prev').addEventListener('click', () => { if (state.page > 1) { state.page -= 1; renderLedger(); } });
    $('page-next').addEventListener('click', () => { state.page += 1; renderLedger(); });
    $('toggle-show-all').addEventListener('click', () => { state.showAll = !state.showAll; state.page = 1; renderLedger(); });

    document.querySelectorAll('#ledger-table thead th[data-sort]').forEach((th) => {
      th.querySelector('.th-btn')?.addEventListener('click', () => {
        const k = th.getAttribute('data-sort');
        if (state.sort.key === k) state.sort.dir = state.sort.dir === 'asc' ? 'desc' : 'asc';
        else { state.sort.key = k; state.sort.dir = k === 'appliedDate' ? 'desc' : 'asc'; }
        saveUiState();
        renderLedger();
      });
    });

    $('kpi-interview-pill').addEventListener('click', (e) => {
      e.stopPropagation();
      state.filters.status = 'interview';
      state.page = 1;
      switchTab('ledger');
      renderAll();
    });

    document.querySelectorAll('.kpi-clickable').forEach((card) => {
      const go = () => {
        const tab = card.getAttribute('data-kpi-tab');
        if (tab) { switchTab(tab); return; }
        const st = card.getAttribute('data-kpi-status');
        if (st) {
          state.filters.status = state.filters.status === st ? 'all' : st;
          state.page = 1;
          switchTab('ledger');
          renderAll();
        }
      };
      card.addEventListener('click', go);
      card.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); go(); } });
    });

    // Vault file loader + WebCrypto unlock + lock
    $('vault-file-input').addEventListener('change', async (e) => {
      const file = e.target.files?.[0];
      if (!file) return;
      try {
        const parsed = JSON.parse(await file.text());
        state.vaultEnvelope = parsed;
        $('vault-error').classList.add('hidden');
        updateVaultAvailabilityUi();
      } catch (err) {
        $('vault-error').textContent = `Invalid JSON file: ${err.message}`;
        $('vault-error').classList.remove('hidden');
      }
    });

    $('vault-unlock-form').addEventListener('submit', async (e) => {
      e.preventDefault();
      const input = $('vault-passphrase');
      const errEl = $('vault-error');
      errEl.classList.add('hidden');
      try {
        const decrypted = await decryptVaultEnvelope(state.vaultEnvelope, input.value);
        input.value = '';
        state.vaultUnlockedData = decrypted;
        updateVaultAvailabilityUi();
      } catch (err) {
        errEl.textContent = err.message || 'Failed to decrypt vault.';
        errEl.classList.remove('hidden');
      }
    });

    $('vault-lock-btn').addEventListener('click', () => {
      state.vaultUnlockedData = null;
      $('vault-passphrase').value = '';
      updateVaultAvailabilityUi();
      renderThreadsView();
      renderPrepView();
    });

    $('threads-refresh-btn').addEventListener('click', refreshLiveThreads);

    $('discover-form').addEventListener('submit', (e) => {
      e.preventDefault();
      runAtsDiscovery();
    });

    $('thread-draft-form').addEventListener('submit', (e) => {
      e.preventDefault();
      submitDraftReply();
    });

    bindResumeStudio();
    $('resumes-refresh-btn').addEventListener('click', fetchLiveResumes);

    $('prep-opportunity-select').addEventListener('change', (e) => {
      state.selectedPrepOpportunityId = e.target.value || '';
      saveUiState();
      const exportBtn = $('prep-export-md-btn');
      if (exportBtn) {
        exportBtn.disabled = !findActivePrepEntry(getPrepPacksList());
      }
    });

    $('prep-generate-btn').addEventListener('click', generatePrepPack);

    $('prep-export-md-btn').addEventListener('click', () => {
      const entry = findActivePrepEntry(getPrepPacksList());
      downloadPrepMarkdown(entry);
    });

    // Offline Coding Practice Lab controls
    resetPracticeCreateForm();

    $('practice-timer-toggle').addEventListener('click', togglePracticeTimer);
    $('practice-timer-reset').addEventListener('click', resetPracticeTimer);

    $('practice-new-btn').addEventListener('click', () => {
      const panel = $('practice-create-panel');
      if (!panel) return;
      const willOpen = panel.classList.contains('hidden');
      panel.classList.toggle('hidden', !willOpen);
      if (willOpen) $('practice-new-title')?.focus();
    });

    $('practice-new-cancel').addEventListener('click', () => {
      $('practice-create-panel')?.classList.add('hidden');
    });

    $('practice-add-case-btn').addEventListener('click', () => {
      appendPracticeCaseRow();
    });

    $('practice-create-form').addEventListener('submit', (e) => {
      e.preventDefault();
      submitCustomPracticeProblem();
    });

    $('practice-hints-toggle').addEventListener('click', () => {
      state.practiceHintsOpen = !state.practiceHintsOpen;
      renderPracticeDetail();
    });

    $('practice-lang').addEventListener('change', (e) => {
      state.practiceLang = e.target.value || 'python';
      saveUiState();
      renderPracticeDetail();
    });

    $('practice-code').addEventListener('input', (e) => {
      const key = practiceDraftKey(state.selectedPracticeId, state.practiceLang);
      state.practiceDrafts.set(key, e.target.value);
      state.practiceDirty.add(key);
      scheduleSaveUiState();
    });

    $('practice-code').addEventListener('keydown', (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
        e.preventDefault();
        runPracticeSolution();
        return;
      }
      if (e.key === 'Tab') {
        e.preventDefault();
        const ta = e.target;
        const start = ta.selectionStart;
        const end = ta.selectionEnd;
        const val = ta.value;
        ta.value = `${val.slice(0, start)}  ${val.slice(end)}`;
        ta.selectionStart = start + 2;
        ta.selectionEnd = start + 2;
        const key = practiceDraftKey(state.selectedPracticeId, state.practiceLang);
        state.practiceDrafts.set(key, ta.value);
        state.practiceDirty.add(key);
        scheduleSaveUiState();
      }
    });

    $('practice-reset-code-btn').addEventListener('click', () => {
      const prob = state.practiceProblems.find((p) => p && p.id === state.selectedPracticeId);
      if (!prob) return;
      const key = practiceDraftKey(prob.id, state.practiceLang);
      state.practiceDrafts.delete(key);
      state.practiceDirty.delete(key);
      saveUiState();
      renderPracticeDetail();
    });

    $('practice-run-btn').addEventListener('click', runPracticeSolution);

    // Screenshot Paste / Drag-and-Drop / File Picker
    $('practice-screenshot-input').addEventListener('change', (e) => {
      const file = e.target.files?.[0];
      if (file) handlePracticeScreenshotFile(file);
    });

    $('practice-screenshot-clear-btn').addEventListener('click', clearPracticeScreenshot);

    const dropzone = $('practice-screenshot-zone');
    if (dropzone) {
      dropzone.addEventListener('dragover', (e) => {
        e.preventDefault();
        dropzone.classList.add('is-dragover');
      });
      dropzone.addEventListener('dragleave', () => {
        dropzone.classList.remove('is-dragover');
      });
      dropzone.addEventListener('drop', (e) => {
        e.preventDefault();
        dropzone.classList.remove('is-dragover');
        const file = e.dataTransfer?.files?.[0];
        if (file) handlePracticeScreenshotFile(file);
      });
    }

    document.addEventListener('paste', (e) => {
      if (state.activeTab !== 'practice' || state.mode !== 'local_live') return;
      const items = e.clipboardData?.items;
      if (!items) return;
      for (const item of Array.from(items)) {
        if (item && item.kind === 'file' && ALLOWED_SCREENSHOT_MIMES.has(String(item.type || '').toLowerCase())) {
          const file = item.getAsFile();
          if (file) {
            e.preventDefault();
            handlePracticeScreenshotFile(file);
            break;
          }
        }
      }
    });

    $('practice-screenshot-toggle').addEventListener('click', () => {
      setPracticeScreenshotOpen(!state.practiceScreenshotOpen);
    });

    $('practice-screenshot-text').addEventListener('keydown', (e) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        analyzePracticeScreenshot();
      }
    });

    $('practice-solve-btn').addEventListener('click', analyzePracticeScreenshot);

    // Live Sync Toggle + Stateful History/Scroll Listeners
    $('live-sync-toggle').addEventListener('click', toggleLiveSync);

    window.addEventListener('hashchange', () => {
      const tab = parseTabFromHash();
      if (tab && tab !== state.activeTab) {
        switchTab(tab, { skipHistory: true });
      }
    });

    window.addEventListener('popstate', () => {
      const tab = parseTabFromHash();
      if (tab && tab !== state.activeTab) {
        switchTab(tab, { skipHistory: true });
      }
    });

    window.addEventListener('scroll', () => {
      scheduleSaveUiState(220);
    }, { passive: true });

    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible' && state.mode === 'local_live' && state.liveSyncEnabled) {
        runBackgroundLiveSync();
      }
    });

    // Antigravity Gemini Swarm & Chat Hub controls
    $('swarm-refresh-btn').addEventListener('click', fetchSwarmStatus);

    // Read-only Swarm Overview panel. It only reads /api/swarm/overview.
    $('swarm-overview-refresh').addEventListener('click', fetchSwarmOverview);
    document.querySelectorAll('#swarm-overview-panes [data-overview-pane]').forEach((btn) => {
      btn.addEventListener('click', () => {
        state.swarmOverviewPane = btn.getAttribute('data-overview-pane') || 'overview';
        renderSwarmOverview();
      });
    });
    $('swarm-msg-agent').addEventListener('change', (e) => {
      state.swarmMessageFilters.agent = e.target.value;
      renderSwarmOverview();
    });
    $('swarm-msg-topic').addEventListener('input', (e) => {
      state.swarmMessageFilters.topic = e.target.value.trim();
      renderSwarmOverview();
    });
    $('swarm-msg-query').addEventListener('input', (e) => {
      state.swarmMessageFilters.query = e.target.value.trim().toLowerCase();
      renderSwarmOverview();
    });

    $('swarm-chat-form').addEventListener('submit', (e) => {
      e.preventDefault();
      sendSwarmChat('chat');
    });

    $('swarm-chat-input').addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && (!e.shiftKey || e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        sendSwarmChat('chat');
      }
    });

    $('swarm-dispatch-btn').addEventListener('click', () => {
      sendSwarmChat('spawn_antigravity');
    });

    document.querySelectorAll('#swarm-quick-actions .swarm-quick-btn').forEach((btn) => {
      btn.addEventListener('click', () => {
        const prompt = btn.getAttribute('data-swarm-prompt') || '';
        const action = btn.getAttribute('data-swarm-action') || 'chat';
        if (!prompt) return;
        if (action === 'prefill_spawn') {
          const inputEl = $('swarm-chat-input');
          if (inputEl) {
            inputEl.value = prompt;
            inputEl.focus();
            inputEl.setSelectionRange(prompt.length, prompt.length);
          }
          showSwarmFeedback('Pre-filled swarm dispatch prompt — edit if needed, then click "Dispatch to Antigravity Swarm".', false);
          return;
        }
        sendSwarmChat(action, prompt);
      });
    });

    $('swarm-improve-form').addEventListener('submit', (e) => {
      e.preventDefault();
      submitSwarmProposal();
    });

    // Reusable Candidate Answer Vault controls
    $('answers-search').addEventListener('input', (e) => {
      state.answersFilters.search = e.target.value;
      scheduleSaveUiState();
      renderAnswersView();
    });

    $('answers-category-filter').addEventListener('change', (e) => {
      state.answersFilters.category = e.target.value || 'all';
      saveUiState();
      renderAnswersView();
    });

    $('answers-status-filter').addEventListener('change', (e) => {
      state.answersFilters.status = e.target.value || 'all';
      saveUiState();
      renderAnswersView();
    });

    $('answers-add-toggle').addEventListener('click', () => {
      state.answersCreateOpen = !state.answersCreateOpen;
      const form = $('answers-create-form');
      if (form) form.classList.toggle('hidden', !state.answersCreateOpen);
      saveUiState();
      if (state.answersCreateOpen) $('answers-new-pattern')?.focus();
    });

    $('answers-new-cancel').addEventListener('click', () => {
      state.answersCreateOpen = false;
      $('answers-create-form')?.classList.add('hidden');
      saveUiState();
    });

    for (const draftFieldId of ['answers-new-pattern', 'answers-new-category', 'answers-new-status', 'answers-new-text', 'answers-new-notes']) {
      const el = $(draftFieldId);
      if (el) {
        const evt = el.tagName === 'SELECT' ? 'change' : 'input';
        el.addEventListener(evt, () => scheduleSaveUiState());
      }
    }

    $('answers-create-form').addEventListener('submit', (e) => {
      e.preventDefault();
      createCandidateAnswer();
    });

    $('answers-copy-swarm').addEventListener('click', copyVerifiedAnswersForSwarm);

    const setAnswerStatusFilter = (st) => {
      state.answersFilters.status = st;
      if ($('answers-status-filter')) $('answers-status-filter').value = st;
      saveUiState();
      renderAnswersView();
    };
    $('answers-stat-needs-input').addEventListener('click', () => setAnswerStatusFilter('needs_input'));
    $('answers-stat-verified').addEventListener('click', () => setAnswerStatusFilter('verified'));
    $('answers-stat-total').addEventListener('click', () => setAnswerStatusFilter('all'));

    // Responsive Grouped Sidebar Rail & Mobile Drawer controls
    $('nav-collapse-toggle').addEventListener('click', toggleSidebarCollapse);
    $('nav-drawer-toggle').addEventListener('click', () => {
      if (window.innerWidth >= 960) return;
      if (state.mobileDrawerOpen) closeMobileDrawer();
      else openMobileDrawer();
    });
    $('nav-drawer-close').addEventListener('click', closeMobileDrawer);
    $('nav-drawer-backdrop').addEventListener('click', closeMobileDrawer);
    window.addEventListener('resize', () => {
      if (window.innerWidth >= 960 && state.mobileDrawerOpen) {
        closeMobileDrawer();
      }
    });
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape' && state.mobileDrawerOpen) {
        closeMobileDrawer();
      }
    });

    // Active Deadlines & Assessments controls
    $('deadlines-hide-completed-toggle').addEventListener('click', () => {
      state.hideCompletedDeadlines = !state.hideCompletedDeadlines;
      renderDeadlinesSection();
    });
    $('assessment-add-toggle').addEventListener('click', () => {
      state.assessmentCreateOpen = !state.assessmentCreateOpen;
      $('assessment-create-form')?.classList.toggle('hidden', !state.assessmentCreateOpen);
      if (state.assessmentCreateOpen) $('assessment-new-company')?.focus();
    });
    $('assessment-new-cancel').addEventListener('click', () => {
      state.assessmentCreateOpen = false;
      $('assessment-create-form')?.classList.add('hidden');
    });
    $('assessment-create-form').addEventListener('submit', (e) => {
      e.preventDefault();
      createAssessment();
    });

    $('fund-search').addEventListener('input', (e) => {
      state.fundraisingFilters.search = e.target.value;
      renderFundraisingView();
    });
    $('fund-stage-filter').addEventListener('change', (e) => {
      state.fundraisingFilters.stage = e.target.value || 'all';
      renderFundraisingView();
    });
    $('fund-import-file').addEventListener('change', (e) => {
      const file = e.target.files && e.target.files[0];
      e.target.value = '';
      if (file) importFundraisingFile(file);
    });

    // Interactive Dabney.moe B2B CRM controls
    $('b2b-search').addEventListener('input', (e) => {
      state.b2bFilters.search = e.target.value;
      scheduleSaveUiState();
      renderB2bCrmSection();
    });
    $('b2b-vertical-filter').addEventListener('change', (e) => {
      state.b2bFilters.vertical = e.target.value || 'all';
      saveUiState();
      renderB2bCrmSection();
    });
    $('b2b-stage-filter').addEventListener('change', (e) => {
      state.b2bFilters.stage = e.target.value || 'all';
      saveUiState();
      renderB2bCrmSection();
    });
    $('b2b-add-toggle').addEventListener('click', () => {
      state.b2bCreateOpen = !state.b2bCreateOpen;
      $('b2b-create-form')?.classList.toggle('hidden', !state.b2bCreateOpen);
      saveUiState();
      if (state.b2bCreateOpen) $('b2b-new-org')?.focus();
    });
    $('b2b-new-cancel').addEventListener('click', () => {
      state.b2bCreateOpen = false;
      $('b2b-create-form')?.classList.add('hidden');
      saveUiState();
    });
    for (const b2bFieldId of ['b2b-new-org', 'b2b-new-vertical', 'b2b-new-stage', 'b2b-new-location', 'b2b-new-rate', 'b2b-new-contact', 'b2b-new-channel', 'b2b-new-pitch']) {
      const el = $(b2bFieldId);
      if (el) {
        const evt = el.tagName === 'SELECT' ? 'change' : 'input';
        el.addEventListener(evt, () => scheduleSaveUiState());
      }
    }
    $('b2b-create-form').addEventListener('submit', (e) => {
      e.preventDefault();
      createB2bLead();
    });

    // Native Browser Apply Queue controls
    $('apply-refresh-btn').addEventListener('click', fetchApplyRuns);

    $('apply-profile-toggle').addEventListener('click', () => {
      state.applyProfileOpen = !state.applyProfileOpen;
      $('apply-profile-panel')?.classList.toggle('hidden', !state.applyProfileOpen);
      $('apply-profile-toggle')?.setAttribute('aria-expanded', state.applyProfileOpen ? 'true' : 'false');
      if (state.applyProfileOpen && !state.applyProfileLoaded) {
        fetchApplyProfile();
      }
    });

    $('apply-prof-cancel').addEventListener('click', () => {
      state.applyProfileOpen = false;
      $('apply-profile-panel')?.classList.add('hidden');
      $('apply-profile-toggle')?.setAttribute('aria-expanded', 'false');
    });

    $('apply-profile-form').addEventListener('submit', (e) => {
      e.preventDefault();
      saveApplyProfile();
    });

    $('apply-search').addEventListener('input', (e) => {
      state.applyFilters.search = e.target.value;
      scheduleSaveUiState();
      renderApplyCandidates();
    });

    $('apply-ats-filter').addEventListener('change', (e) => {
      state.applyFilters.ats = e.target.value || 'all';
      saveUiState();
      renderApplyCandidates();
    });

    $('apply-mode-select').addEventListener('change', (e) => {
      state.applyMode = e.target.value || 'dry_run';
      saveUiState();
      renderApplyCandidates();
    });

    $('apply-suggest-btn').addEventListener('click', suggestSafeApplyBatch);

    $('apply-clear-selection').addEventListener('click', () => {
      state.applySelectedIds.clear();
      renderApplyCandidates();
    });

    $('apply-review-btn').addEventListener('click', reviewApplyBatch);
    $('apply-launch-btn').addEventListener('click', createAndLaunchApplyBatch);

    // Global Hybrid Search Command Palette (Cmd/Ctrl+K)
    $('global-search-trigger').addEventListener('click', openGlobalSearch);
    $('global-search-close').addEventListener('click', closeGlobalSearch);
    $('global-search-backdrop').addEventListener('click', closeGlobalSearch);

    // Interactive Interview Prep Studio & Accessible Career Guide Slide-Over
    $('guide-drawer-trigger').addEventListener('click', openGuideDrawer);
    $('swarm-open-guide-btn').addEventListener('click', openGuideDrawer);
    $('guide-drawer-close').addEventListener('click', closeGuideDrawer);
    $('guide-drawer-backdrop').addEventListener('click', closeGuideDrawer);
    $('guide-chat-form').addEventListener('submit', (e) => {
      e.preventDefault();
      sendGuideMessage($('guide-chat-input')?.value || '');
    });

    $('prep-new-module-btn').addEventListener('click', () => {
      state.prepStudioCreateOpen = !state.prepStudioCreateOpen;
      $('prep-studio-create-panel')?.classList.toggle('hidden', !state.prepStudioCreateOpen);
      if (state.prepStudioCreateOpen) $('prep-new-title')?.focus();
    });
    $('prep-new-cancel').addEventListener('click', () => {
      state.prepStudioCreateOpen = false;
      $('prep-studio-create-panel')?.classList.add('hidden');
    });
    $('prep-studio-create-form').addEventListener('submit', (e) => {
      e.preventDefault();
      submitNewPrepModule();
    });
    $('prep-glossary-toggle').addEventListener('click', () => {
      state.prepGlossaryOpen = !state.prepGlossaryOpen;
      renderPrepGlossary();
      if (state.prepGlossaryOpen) $('prep-glossary-search')?.focus();
    });
    $('prep-glossary-search').addEventListener('input', (e) => {
      state.prepGlossaryQuery = e.target.value;
      renderPrepGlossary();
    });

    document.addEventListener('click', (e) => {
      const pop = $('cite-popover');
      if (!pop || pop.classList.contains('hidden')) return;
      if (pop.contains(e.target) || (state.activeCiteTrigger && state.activeCiteTrigger.contains(e.target))) {
        return;
      }
      closeCitePopover();
    });

    $('global-search-input').addEventListener('input', (e) => {
      state.globalSearchQuery = e.target.value;
      state.globalSearchSelectedIdx = 0;
      scheduleGlobalSearch();
    });

    $('global-search-input').addEventListener('keydown', (e) => {
      const hits = state.globalSearchHits || [];
      if (e.key === 'Escape') {
        e.preventDefault();
        closeGlobalSearch();
      } else if (e.key === 'ArrowDown') {
        e.preventDefault();
        if (hits.length) {
          state.globalSearchSelectedIdx = (state.globalSearchSelectedIdx + 1) % hits.length;
          renderGlobalSearchResults();
        }
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        if (hits.length) {
          state.globalSearchSelectedIdx = (state.globalSearchSelectedIdx - 1 + hits.length) % hits.length;
          renderGlobalSearchResults();
        }
      } else if (e.key === 'Enter') {
        e.preventDefault();
        if (hits[state.globalSearchSelectedIdx]) {
          jumpToGlobalSearchHit(hits[state.globalSearchSelectedIdx]);
        }
      }
    });

    $('display-mode-toggle').addEventListener('click', () => cycleDisplayMode());
    $('sidebar-display-mode-btn').addEventListener('click', () => cycleDisplayMode());

    document.querySelectorAll('.mobile-nav-btn[data-mobile-tab]').forEach((btn) => {
      btn.addEventListener('click', () => switchTab(btn.getAttribute('data-mobile-tab') || 'overview'));
    });
    $('mobile-nav-search').addEventListener('click', openGlobalSearch);
    $('mobile-nav-menu').addEventListener('click', () => {
      if (state.mobileDrawerOpen) closeMobileDrawer();
      else openMobileDrawer();
    });

    function isEditableElement(el) {
      if (!el) return false;
      const tag = String(el.tagName || '').toUpperCase();
      return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || Boolean(el.isContentEditable);
    }

    function collectTvFocusables() {
      const activePanel = $(`panel-${state.activeTab}`);
      const roots = [$('app-sidebar'), document.querySelector('.topbar-actions'), activePanel].filter(Boolean);
      const seen = new Set();
      const out = [];
      for (const root of roots) {
        const nodes = root.querySelectorAll(
          '.nav-tab, .kpi-clickable, .deadline-card, button:not([disabled]), a[href], summary, [tabindex="0"]'
        );
        for (const el of nodes) {
          if (seen.has(el)) continue;
          if (el.closest('.hidden')) continue;
          const rect = el.getBoundingClientRect();
          if (rect.width < 4 || rect.height < 4) continue;
          seen.add(el);
          out.push({ el, rect });
        }
      }
      return out;
    }

    function moveTvSpatialFocus(direction) {
      const candidates = collectTvFocusables();
      if (!candidates.length) return false;
      const current = document.activeElement;
      const currentEntry = candidates.find((c) => c.el === current);
      if (!currentEntry) {
        const fallback = document.querySelector('.nav-tab.is-active') || candidates[0].el;
        fallback.focus();
        fallback.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
        return true;
      }

      const inSidebar = Boolean(current.closest('#app-sidebar'));
      const curRect = currentEntry.rect;
      const cx = curRect.left + curRect.width / 2;
      const cy = curRect.top + curRect.height / 2;

      // Clean cross-region handoff between sidebar rail and main panel.
      if (inSidebar && direction === 'ArrowRight') {
        const mainCandidates = candidates.filter((c) => !c.el.closest('#app-sidebar') && !c.el.closest('.topbar-actions'));
        if (mainCandidates.length) {
          let best = mainCandidates[0];
          let bestDist = Infinity;
          for (const c of mainCandidates) {
            const dy = Math.abs(c.rect.top + c.rect.height / 2 - cy);
            const dx = Math.max(0, c.rect.left - curRect.right);
            const score = dx + dy * 1.4;
            if (score < bestDist) {
              bestDist = score;
              best = c;
            }
          }
          best.el.focus();
          best.el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
          return true;
        }
      }

      let best = null;
      let bestScore = Infinity;
      for (const c of candidates) {
        if (c.el === current) continue;
        // Avoid stepping from a card directly into one of its own child buttons on vertical moves unless ArrowDown.
        if (current.contains(c.el) && direction !== 'ArrowDown' && direction !== 'ArrowRight') continue;
        const tx = c.rect.left + c.rect.width / 2;
        const ty = c.rect.top + c.rect.height / 2;
        const dx = tx - cx;
        const dy = ty - cy;

        let primary = 0;
        let ortho = 0;
        if (direction === 'ArrowDown') {
          if (dy <= 6) continue;
          primary = dy;
          ortho = Math.abs(dx);
        } else if (direction === 'ArrowUp') {
          if (dy >= -6) continue;
          primary = -dy;
          ortho = Math.abs(dx);
        } else if (direction === 'ArrowRight') {
          if (dx <= 6) continue;
          primary = dx;
          ortho = Math.abs(dy);
        } else if (direction === 'ArrowLeft') {
          if (dx >= -6) continue;
          primary = -dx;
          ortho = Math.abs(dy);
        }

        const score = primary + ortho * 2.2;
        if (score < bestScore) {
          bestScore = score;
          best = c;
        }
      }

      if (!best && !inSidebar && direction === 'ArrowLeft') {
        const activeTabBtn = document.querySelector('#app-sidebar .nav-tab.is-active') || document.querySelector('#app-sidebar .nav-tab');
        if (activeTabBtn) {
          activeTabBtn.focus();
          activeTabBtn.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
          return true;
        }
      }

      if (best) {
        best.el.focus();
        best.el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
        return true;
      }
      return false;
    }

    document.addEventListener('keydown', (e) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        if (state.globalSearchOpen) closeGlobalSearch();
        else openGlobalSearch();
        return;
      }
      if (e.key === 'Escape' && !$('cite-popover')?.classList.contains('hidden')) {
        e.preventDefault();
        const prevTrigger = state.activeCiteTrigger;
        closeCitePopover();
        if (prevTrigger) prevTrigger.focus();
        return;
      }
      if (e.key === 'Escape' && state.guideOpen) {
        e.preventDefault();
        closeGuideDrawer();
        return;
      }
      if (e.key === 'Escape' && state.globalSearchOpen) {
        e.preventDefault();
        closeGlobalSearch();
        return;
      }
      if (e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey && e.key.toLowerCase() === 't' && !isEditableElement(document.activeElement)) {
        e.preventDefault();
        cycleDisplayMode();
        return;
      }
      if (document.body.classList.contains('tv-mode') && !state.globalSearchOpen && !isEditableElement(document.activeElement)) {
        if (e.key === 'ArrowUp' || e.key === 'ArrowDown' || e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
          if (moveTvSpatialFocus(e.key)) {
            e.preventDefault();
          }
        } else if (e.key === 'Enter' && document.activeElement?.classList.contains('deadline-card')) {
          const primaryBtn = document.activeElement.querySelector('.deadline-primary-btn, button');
          if (primaryBtn) {
            e.preventDefault();
            primaryBtn.click();
          }
        } else if (e.key === 'Escape') {
          if (state.mobileDrawerOpen) {
            e.preventDefault();
            closeMobileDrawer();
          } else {
            const activeTabBtn = document.querySelector('#app-sidebar .nav-tab.is-active');
            if (activeTabBtn && document.activeElement !== activeTabBtn) {
              e.preventDefault();
              activeTabBtn.focus();
            }
          }
        }
      }
    });

    // Interactive Demo Tour Bar controls
    $('demo-dismiss-btn').addEventListener('click', () => {
      $('demo-bar').classList.add('hidden');
    });

    $('demo-btn-lock').addEventListener('click', () => {
      const company = state.demoInfo?.recruiterLockCompany || 'apex-quant-labs';
      runDemoPolicyCheck(company, `${company}-direct-01`, 'RecruiterLock');
    });

    $('demo-btn-cap').addEventListener('click', () => {
      const company = state.demoInfo?.capCompany || 'nimbus-cloud';
      runDemoPolicyCheck(company, `${company}-4th-role`, 'RollingCap');
    });

    $('demo-btn-comms').addEventListener('click', () => {
      const oppId = state.demoInfo?.interviewOpportunityId || 'helios-silicon-gpu-01';
      if (state.demoCommsStep % 2 === 0) {
        switchTab('threads');
        showDemoResult(
          `<span>Showing <strong>Recruiter Threads</strong> — inspect the LinkedIn InMail draft and click <em>Approve Draft Reply</em> (never auto-sent). Click button #3 again to inspect <strong>Interview Prep</strong> (${esc(oppId)}).</span>`,
          'ok'
        );
      } else {
        switchTab('prep');
        showDemoResult(
          `<span>Showing <strong>Interview Prep Packs</strong> — exact SHA-256 submitted resume &amp; technical drills bound to <code>${esc(oppId)}</code>.</span>`,
          'ok'
        );
      }
      state.demoCommsStep += 1;
    });

    $('demo-btn-vault').addEventListener('click', runDemoVaultUnlock);

    document.addEventListener('keydown', (e) => {
      if (e.key === '/' && !['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName)) {
        e.preventDefault();
        switchTab('ledger');
        $('search-input').focus();
      }
    });
  }

  function browserInvoke(command, args) {
    const tauri = window.__TAURI__;
    if (tauri && tauri.core && typeof tauri.core.invoke === 'function') {
      return tauri.core.invoke(command, args || {});
    }
    const internals = window.__TAURI_INTERNALS__;
    if (internals && typeof internals.invoke === 'function') {
      return internals.invoke(command, args || {});
    }
    return null;
  }

  function setBrowserStatus(message, isError) {
    const el = $('browser-status');
    if (!el) return;
    el.textContent = message || '';
    el.classList.toggle('is-error', Boolean(isError));
  }

  async function browserRequest(command, args, http) {
    const pending = browserInvoke(command, args);
    if (pending) {
      try {
        return await pending;
      } catch (err) {
        throw new Error(err && err.message ? err.message : String(err));
      }
    }
    const resp = await fetch(http.path, {
      method: http.method,
      headers: http.body ? { 'Content-Type': 'application/json' } : undefined,
      body: http.body ? JSON.stringify(http.body) : undefined,
      cache: 'no-cache',
    });
    const payload = await resp.json().catch(() => ({}));
    if (!resp.ok) {
      throw new Error(payload.error || `request failed (${resp.status})`);
    }
    return payload;
  }

  function renderBrowserScripts() {
    const list = $('browser-script-list');
    if (!list) return;
    list.replaceChildren();
    const builtin = state.browserBuiltin;
    if (builtin) {
      list.appendChild(browserScriptRow(builtin, true));
    }
    for (const script of state.browserScripts) {
      list.appendChild(browserScriptRow(script, false));
    }
  }

  function browserScriptRow(script, locked) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'browser-script-row';
    if (state.browserSelectedId === script.id) btn.classList.add('is-selected');
    const name = document.createElement('span');
    name.textContent = script.name || script.id;
    const meta = document.createElement('span');
    meta.className = 'card-desc';
    const stateLabel = locked
      ? (script.enabled ? 'on' : 'off')
      : (script.enabled ? 'enabled' : 'disabled');
    meta.textContent = `${script.language || 'js'} · ${script.match_pattern || '*'} · ${stateLabel}`;
    btn.appendChild(name);
    btn.appendChild(meta);
    btn.addEventListener('click', () => selectBrowserScript(script, locked));
    return btn;
  }

  function selectBrowserScript(script, locked) {
    state.browserSelectedId = script.id;
    state.browserLocked = locked;
    $('browser-script-id').value = script.id || '';
    $('browser-script-name').value = script.name || '';
    $('browser-script-language').value = script.language === 'ts' ? 'ts' : 'js';
    $('browser-script-pattern').value = script.match_pattern || '*';
    $('browser-script-enabled').checked = script.enabled !== false;
    $('browser-script-source').value = script.source || '';
    const lockedFields = locked;
    $('browser-script-name').disabled = lockedFields;
    $('browser-script-language').disabled = lockedFields;
    $('browser-script-pattern').disabled = lockedFields;
    $('browser-script-enabled').disabled = false;
    $('browser-script-source').readOnly = lockedFields;
    $('browser-script-source').disabled = lockedFields;
    $('browser-save-script-btn').disabled = false;
    $('browser-delete-script-btn').disabled = lockedFields;
    renderBrowserScripts();
  }

  function resetBrowserEditor() {
    state.browserSelectedId = null;
    state.browserLocked = false;
    $('browser-script-id').value = '';
    $('browser-script-name').value = '';
    $('browser-script-language').value = 'js';
    $('browser-script-pattern').value = '*';
    $('browser-script-enabled').checked = true;
    $('browser-script-source').value = '';
    for (const id of ['browser-script-name', 'browser-script-language', 'browser-script-pattern', 'browser-script-enabled', 'browser-save-script-btn', 'browser-delete-script-btn']) {
      $(id).disabled = false;
    }
    $('browser-script-source').readOnly = false;
    $('browser-script-source').disabled = false;
    renderBrowserScripts();
  }

  async function loadBrowserScripts() {
    const note = $('browser-shell-note');
    const goBtn = $('browser-go-btn');
    const urlInput = $('browser-url');
    const desktop = Boolean(window.__TAURI_INTERNALS__ || window.__TAURI__);
    if (goBtn) {
      goBtn.disabled = !desktop;
      goBtn.title = desktop ? 'Open URL in embedded Tauri webview' : 'Embedded webview requires HuntOS desktop shell (hunt-desktop --ui)';
    }
    if (urlInput) {
      urlInput.disabled = !desktop;
    }
    if (note) {
      note.textContent = desktop
        ? 'Document-start injection is active in this desktop shell. The attention mask is on for every http(s) page until you turn it off.'
        : 'Embedded webview requires the HuntOS desktop shell (hunt-desktop --ui). In local web mode, Open is disabled — you can still inspect and edit saved page scripts on the right.';
    }
    try {
      const payload = await browserRequest('browser_list_scripts', {}, { path: '/api/browser/scripts', method: 'GET' });
      state.browserBuiltin = payload.builtin || null;
      state.browserScripts = Array.isArray(payload.scripts) ? payload.scripts : [];
      renderBrowserScripts();
      if (state.browserBuiltin && !state.browserSelectedId) {
        selectBrowserScript(state.browserBuiltin, true);
      }
    } catch (err) {
      setBrowserStatus(err.message || 'Could not load scripts', true);
    }
  }

  function browserViewportPayload(visible) {
    const el = $('browser-viewport');
    const rect = el ? el.getBoundingClientRect() : { left: 0, top: 0, width: 0, height: 0 };
    const showing = visible !== false && state.activeTab === 'browser' && rect.width >= 2 && rect.height >= 2;
    return {
      visible: showing,
      x: rect.left,
      y: rect.top,
      width: rect.width,
      height: rect.height,
    };
  }

  async function postBrowserViewport(visible) {
    if (!window.__TAURI_INTERNALS__ && !window.__TAURI__) return;
    try {
      const placed = await browserRequest('browser_set_viewport', browserViewportPayload(visible), { path: '/api/browser/viewport', method: 'POST' });
      if (state.browserAwaitingPage && placed && placed.shown && state.browserUrl) {
        state.browserAwaitingPage = false;
        setBrowserStatus(`Injecting scripts on ${state.browserUrl}`, false);
      }
    } catch (err) {
      setBrowserStatus(err.message || 'Could not place the embedded page', true);
    }
  }

  function scheduleBrowserViewport() {
    if (state.browserViewportFrame) cancelAnimationFrame(state.browserViewportFrame);
    state.browserViewportFrame = requestAnimationFrame(() => {
      state.browserViewportFrame = 0;
      if (state.activeTab === 'browser') postBrowserViewport(true);
    });
  }

  async function openBrowserUrl(event) {
    event.preventDefault();
    const desktop = Boolean(window.__TAURI_INTERNALS__ || window.__TAURI__);
    if (!desktop) {
      setBrowserStatus('Embedded webview requires launching HuntOS desktop (hunt-desktop --ui).', true);
      return;
    }
    const url = $('browser-url').value.trim();
    state.browserUrl = url;
    try {
      await applyBrowserUserAgent();
      const opened = await browserRequest('browser_navigate', { url }, {
        path: '/api/browser/navigate',
        method: 'POST',
        body: { url },
      });
      if (opened && opened.injected) {
        state.browserAwaitingPage = false;
        setBrowserStatus(`Injecting scripts on ${url}`, false);
      } else {
        state.browserAwaitingPage = true;
        setBrowserStatus('The page area is not ready yet.', false);
      }
      scheduleBrowserViewport();
    } catch (err) {
      state.browserAwaitingPage = false;
      setBrowserStatus(err.message || 'Navigation failed', true);
    }
  }

  async function applyBrowserUserAgent() {
    const select = $('browser-user-agent');
    if (!select) return;
    const id = select.value || 'default';
    localStorage.setItem('huntos.browser.userAgent', id);
    if (!window.__TAURI_INTERNALS__ && !window.__TAURI__) return;
    await browserRequest('browser_set_user_agent', { id }, {
      path: '/api/browser/user-agent',
      method: 'POST',
      body: { id },
    });
  }

  async function saveBrowserScript(event) {
    event.preventDefault();
    const id = $('browser-script-id').value.trim();
    const builtin = state.browserBuiltin;
    const body = state.browserLocked && builtin
      ? {
          id: builtin.id,
          name: builtin.name,
          language: builtin.language || 'js',
          source: builtin.source,
          enabled: $('browser-script-enabled').checked,
          match_pattern: builtin.match_pattern || '*',
        }
      : {
          id: id || null,
          name: $('browser-script-name').value,
          language: $('browser-script-language').value,
          source: $('browser-script-source').value,
          enabled: $('browser-script-enabled').checked,
          match_pattern: $('browser-script-pattern').value || '*',
        };
    try {
      const saved = await browserRequest('browser_upsert_script', { script: body }, {
        path: '/api/browser/scripts',
        method: 'POST',
        body,
      });
      setBrowserStatus(`Saved ${saved.name || 'script'}`, false);
      state.browserSelectedId = saved.id || null;
      await loadBrowserScripts();
      if (saved.id && state.browserBuiltin && saved.id === state.browserBuiltin.id) {
        selectBrowserScript(state.browserBuiltin, true);
      } else if (saved.id) {
        const match = state.browserScripts.find((script) => script.id === saved.id);
        if (match) selectBrowserScript(match, false);
      }
      scheduleBrowserViewport();
    } catch (err) {
      setBrowserStatus(err.message || 'Save failed', true);
    }
  }

  async function deleteBrowserScript() {
    const id = $('browser-script-id').value.trim();
    if (!id || state.browserLocked) return;
    try {
      await browserRequest('browser_delete_script', { id }, {
        path: `/api/browser/scripts/${encodeURIComponent(id)}`,
        method: 'DELETE',
      });
      setBrowserStatus('Script deleted', false);
      resetBrowserEditor();
      await loadBrowserScripts();
      scheduleBrowserViewport();
    } catch (err) {
      setBrowserStatus(err.message || 'Delete failed', true);
    }
  }

  // --- Company Watchlist & Live New-Job-Posting Monitor --------------------
  const WATCHLIST_ATS_LABELS = {
    greenhouse: 'Greenhouse',
    ashby: 'Ashby',
    lever: 'Lever',
    workday: 'Workday CXS',
    icims: 'iCIMS',
    oracle: 'Oracle / Taleo',
    custom: 'Custom',
    unknown: 'Unknown',
  };

  function setWatchlistStatus(message, isError = false) {
    state.watchlistStatusMsg = message || '';
    state.watchlistStatusIsError = Boolean(isError);
    const box = $('watchlist-status');
    if (!box) return;
    box.textContent = state.watchlistStatusMsg;
    box.classList.toggle('hidden', !state.watchlistStatusMsg);
    box.classList.toggle('is-error', state.watchlistStatusIsError);
  }

  function applyWatchlistPayload(payload) {
    if (!payload || typeof payload !== 'object') return;
    if (Array.isArray(payload.companies)) state.watchlistCompanies = payload.companies;
    if (Array.isArray(payload.postings)) state.watchlistPostings = payload.postings;
    if (payload.summary) state.watchlistSummary = payload.summary;
    if (payload.mode) state.watchlistMode = payload.mode;
  }

  async function refreshWatchlist() {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch('/api/watchlist', { cache: 'no-cache' });
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      const data = await resp.json();
      applyWatchlistPayload(data);
      renderWatchlistView();
    } catch (err) {
      setWatchlistStatus(`Failed to load watchlist: ${err.message || err}`, true);
    }
  }

  async function syncWatchlistFromApps() {
    if (state.mode !== 'local_live' || state.watchlistBusy) return;
    state.watchlistBusy = true;
    setWatchlistStatus('Syncing watched companies from tracked applications…', false);
    renderWatchlistView();
    try {
      const resp = await fetch('/api/watchlist/sync-from-apps', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `HTTP ${resp.status}`);
      applyWatchlistPayload(data);
      const r = data.report || {};
      setWatchlistStatus(
        `Synced ${r.companies_synced || 0} companies (${r.companies_created || 0} new, ${r.companies_updated || 0} updated, ${r.postings_marked_applied || 0} postings marked applied).`,
        false
      );
    } catch (err) {
      setWatchlistStatus(`Watchlist sync failed: ${err.message || err}`, true);
    } finally {
      state.watchlistBusy = false;
      renderWatchlistView();
    }
  }

  async function scanAllWatchlist() {
    if (state.mode !== 'local_live' || state.watchlistBusy) return;
    state.watchlistBusy = true;
    setWatchlistStatus('Scanning active watched companies for newly posted reqs…', false);
    renderWatchlistView();
    try {
      const resp = await fetch('/api/watchlist/scan', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ limit: 15 }),
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `HTTP ${resp.status}`);
      applyWatchlistPayload(data);
      setWatchlistStatus(
        `Scan complete: ${data.scanned || 0} scanned, ${data.skipped || 0} skipped, ${data.failed || 0} failed · ${data.newly_discovered || 0} brand-new posting${data.newly_discovered === 1 ? '' : 's'} discovered.`,
        false
      );
    } catch (err) {
      setWatchlistStatus(`Watchlist scan failed: ${err.message || err}`, true);
    } finally {
      state.watchlistBusy = false;
      renderWatchlistView();
    }
  }

  async function scanOneWatchedCompany(company) {
    if (state.mode !== 'local_live' || !company || state.watchlistScanningIds.has(company.id)) return;
    state.watchlistScanningIds.add(company.id);
    setWatchlistStatus(`Scanning ${company.name}…`, false);
    renderWatchlistView();
    try {
      const resp = await fetch(`/api/watchlist/${encodeURIComponent(company.id)}/scan`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `HTTP ${resp.status}`);
      await refreshWatchlist();
      if (data.status === 'scanned' && data.report) {
        setWatchlistStatus(
          `${company.name}: fetched ${data.report.fetched_count}, ${data.report.new_count} new, ${data.report.already_applied_count} already applied.`,
          false
        );
      } else if (data.status === 'skipped') {
        setWatchlistStatus(`${company.name} skipped: ${data.skipped_reason || 'unsupported ATS'}`, false);
      } else {
        setWatchlistStatus(`${company.name} scan failed: ${data.error || 'unknown error'}`, true);
      }
    } catch (err) {
      setWatchlistStatus(`Scan failed for ${company.name}: ${err.message || err}`, true);
    } finally {
      state.watchlistScanningIds.delete(company.id);
      renderWatchlistView();
    }
  }

  async function submitCreateWatchedCompany(event) {
    event.preventDefault();
    if (state.mode !== 'local_live' || state.watchlistBusy) return;
    const name = ($('watchlist-new-name')?.value || '').trim();
    if (!name) {
      setWatchlistStatus('Company name is required.', true);
      return;
    }
    const payload = {
      name,
      ats: $('watchlist-new-ats')?.value || 'unknown',
      priority: $('watchlist-new-priority')?.value || 'normal',
      board_token: ($('watchlist-new-token')?.value || '').trim(),
      careers_url: ($('watchlist-new-url')?.value || '').trim(),
      keyword_filter: ($('watchlist-new-keywords')?.value || '').trim(),
      notes: ($('watchlist-new-notes')?.value || '').trim(),
      watch_enabled: true,
    };
    state.watchlistBusy = true;
    try {
      const resp = await fetch('/api/watchlist', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `HTTP ${resp.status}`);
      $('watchlist-create-form')?.reset();
      state.watchlistCreateOpen = false;
      await refreshWatchlist();
      setWatchlistStatus(`Added ${data.company?.name || name} to Watchlist.`, false);
    } catch (err) {
      setWatchlistStatus(`Could not add company: ${err.message || err}`, true);
    } finally {
      state.watchlistBusy = false;
      renderWatchlistView();
    }
  }

  async function patchWatchedCompany(companyId, patch) {
    if (state.mode !== 'local_live') return;
    try {
      const resp = await fetch(`/api/watchlist/${encodeURIComponent(companyId)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(patch),
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `HTTP ${resp.status}`);
      await refreshWatchlist();
    } catch (err) {
      setWatchlistStatus(`Update failed: ${err.message || err}`, true);
    }
  }

  async function deleteWatchedCompany(company) {
    if (state.mode !== 'local_live' || !company) return;
    if (state.watchlistDeleteConfirmId !== company.id) {
      state.watchlistDeleteConfirmId = company.id;
      renderWatchlistView();
      return;
    }
    state.watchlistDeleteConfirmId = '';
    try {
      const resp = await fetch(`/api/watchlist/${encodeURIComponent(company.id)}`, {
        method: 'DELETE',
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `HTTP ${resp.status}`);
      await refreshWatchlist();
      setWatchlistStatus(`Removed ${company.name} from Watchlist.`, false);
    } catch (err) {
      setWatchlistStatus(`Delete failed: ${err.message || err}`, true);
    }
  }

  async function queueDiscoveredPosting(posting) {
    if (state.mode !== 'local_live' || !posting) return;
    try {
      const resp = await fetch(`/api/watchlist/postings/${encodeURIComponent(posting.id)}/queue`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `HTTP ${resp.status}`);
      setWatchlistStatus(
        `Queued "${posting.title}" (${posting.company_name}) into your Application Ledger.`,
        false
      );
      await Promise.all([refreshWatchlist(), runBackgroundLiveSync()]);
    } catch (err) {
      setWatchlistStatus(`Queue failed: ${err.message || err}`, true);
    }
  }

  async function dismissDiscoveredPosting(posting) {
    if (state.mode !== 'local_live' || !posting) return;
    try {
      const resp = await fetch(`/api/watchlist/postings/${encodeURIComponent(posting.id)}/dismiss`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: '{}',
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `HTTP ${resp.status}`);
      setWatchlistStatus(`Dismissed "${posting.title}".`, false);
      await refreshWatchlist();
    } catch (err) {
      setWatchlistStatus(`Dismiss failed: ${err.message || err}`, true);
    }
  }

  function renderWatchlistView() {
    const isLive = state.mode === 'local_live';
    const staticNotice = $('watchlist-static-notice');
    const liveWrap = $('watchlist-live-wrap');
    const countPill = $('watchlist-count-pill');
    const summary = state.watchlistSummary || {
      total_companies: state.watchlistCompanies.length,
      enabled_companies: state.watchlistCompanies.filter((c) => c && c.watch_enabled).length,
      total_new: state.watchlistPostings.filter((p) => p && p.status === 'new').length,
      total_open: state.watchlistCompanies.reduce((acc, c) => acc + Number(c?.open_count || 0), 0),
    };

    if (staticNotice) staticNotice.classList.toggle('hidden', isLive);
    if (liveWrap) liveWrap.classList.toggle('hidden', !isLive);
    if (countPill) {
      const newCount = Number(summary.total_new || 0);
      countPill.textContent = String(newCount);
      countPill.classList.toggle('hidden', !isLive || newCount === 0);
    }

    if (!isLive) return;

    if ($('watchlist-stat-companies')) $('watchlist-stat-companies').textContent = String(summary.total_companies || 0);
    if ($('watchlist-stat-enabled')) $('watchlist-stat-enabled').textContent = String(summary.enabled_companies || 0);
    if ($('watchlist-stat-new')) $('watchlist-stat-new').textContent = String(summary.total_new || 0);
    if ($('watchlist-stat-open')) $('watchlist-stat-open').textContent = String(summary.total_open || 0);

    const createForm = $('watchlist-create-form');
    const addBtn = $('watchlist-add-toggle');
    if (createForm) createForm.classList.toggle('hidden', !state.watchlistCreateOpen);
    if (addBtn) addBtn.setAttribute('aria-expanded', state.watchlistCreateOpen ? 'true' : 'false');

    const syncBtn = $('watchlist-sync-btn');
    const scanBtn = $('watchlist-scan-all-btn');
    if (syncBtn) syncBtn.disabled = state.watchlistBusy;
    if (scanBtn) {
      scanBtn.disabled = state.watchlistBusy;
      scanBtn.textContent = state.watchlistBusy ? 'Scanning…' : 'Scan New Postings';
    }

    const pillsWrap = $('watchlist-filter-pills');
    if (pillsWrap) {
      pillsWrap.querySelectorAll('[data-watchlist-filter]').forEach((btn) => {
        btn.classList.toggle('is-active', btn.dataset.watchlistFilter === state.watchlistFilter);
      });
    }

    const q = String(state.watchlistSearch || '').trim().toLowerCase();
    const filter = state.watchlistFilter || 'all';

    const filteredCompanies = (state.watchlistCompanies || []).filter((c) => {
      if (!c) return false;
      if (filter === 'has_new' && Number(c.new_count || 0) <= 0) return false;
      if (filter === 'high' && c.priority !== 'high') return false;
      if (['workday', 'ashby', 'greenhouse'].includes(filter) && c.ats !== filter) return false;
      if (q) {
        const hay = [c.name, c.slug, c.ats, c.board_token, c.keyword_filter, c.notes]
          .join(' ')
          .toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });

    const allowedCompanyIds = new Set(filteredCompanies.map((c) => c.id));
    const postingStatusFilter = state.watchlistPostingFilter || 'new';
    const filteredPostings = (state.watchlistPostings || []).filter((p) => {
      if (!p) return false;
      if (postingStatusFilter !== 'all' && p.status !== postingStatusFilter) return false;
      if (filter !== 'all' && !allowedCompanyIds.has(p.company_id)) return false;
      if (q) {
        const hay = [p.company_name, p.company_slug, p.title, p.req_id, p.location, p.ats, p.status]
          .join(' ')
          .toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });

    const postingsCountEl = $('watchlist-postings-count');
    if (postingsCountEl) {
      postingsCountEl.textContent = `${filteredPostings.length} posting${filteredPostings.length === 1 ? '' : 's'}`;
    }

    const postingsList = $('watchlist-postings-list');
    if (postingsList) {
      postingsList.replaceChildren();
      if (!filteredPostings.length) {
        postingsList.appendChild(
          createEl(
            'div',
            'vault-item',
            postingStatusFilter === 'new'
              ? 'No unseen new postings match the current filter. Click "Scan New Postings" to poll watched ATS boards.'
              : 'No discovered postings match the current filter.'
          )
        );
      } else {
        for (const posting of filteredPostings) {
          const row = createEl('div', `watchlist-posting-row${posting.status === 'new' ? ' is-new' : ''}`);
          const main = createEl('div', 'watchlist-posting-main');
          main.appendChild(createEl('div', 'watchlist-posting-title', posting.title || 'Untitled Role'));

          const meta = createEl('div', 'watchlist-posting-meta');
          meta.appendChild(createEl('span', 'chip', posting.company_name || posting.company_slug || 'Company'));
          meta.appendChild(createEl('span', 'chip', WATCHLIST_ATS_LABELS[posting.ats] || posting.ats || 'ATS'));
          if (posting.req_id) meta.appendChild(createEl('span', 'chip tabular', `Req ${posting.req_id}`));
          if (posting.location) meta.appendChild(createEl('span', '', posting.location));
          if (posting.remote_eligible) meta.appendChild(createEl('span', 'chip', 'Remote'));
          meta.appendChild(
            createEl(
              'span',
              `chip${posting.status === 'new' ? ' watchlist-badge-new' : ''}`,
              posting.status || 'new'
            )
          );
          main.appendChild(meta);
          row.appendChild(main);

          const actions = createEl('div', 'watchlist-posting-actions');
          if (posting.url && /^https?:\/\//i.test(posting.url)) {
            const link = createEl('a', 'btn btn-sm btn-ghost', 'Open JD');
            link.href = posting.url;
            link.target = '_blank';
            link.rel = 'noopener noreferrer';
            actions.appendChild(link);
          }
          if (posting.status === 'new') {
            const queueBtn = createEl('button', 'btn btn-primary btn-sm', 'Queue to Apply');
            queueBtn.type = 'button';
            queueBtn.addEventListener('click', () => queueDiscoveredPosting(posting));
            actions.appendChild(queueBtn);

            const dismissBtn = createEl('button', 'btn btn-sm btn-ghost', 'Dismiss');
            dismissBtn.type = 'button';
            dismissBtn.addEventListener('click', () => dismissDiscoveredPosting(posting));
            actions.appendChild(dismissBtn);
          }
          row.appendChild(actions);
          postingsList.appendChild(row);
        }
      }
    }

    const companiesCountEl = $('watchlist-companies-count');
    if (companiesCountEl) {
      companiesCountEl.textContent = `${filteredCompanies.length} compan${filteredCompanies.length === 1 ? 'y' : 'ies'}`;
    }

    const companiesList = $('watchlist-companies-list');
    if (companiesList) {
      companiesList.replaceChildren();
      if (!filteredCompanies.length) {
        companiesList.appendChild(
          createEl(
            'div',
            'vault-item',
            'No watched companies match your filter. Click "Sync from Applied" or "+ Watch Company" to start monitoring.'
          )
        );
      } else {
        for (const company of filteredCompanies) {
          const card = createEl(
            'article',
            `watchlist-company-card${company.watch_enabled ? '' : ' is-paused'}`
          );

          const head = createEl('div', 'watchlist-company-head');
          const titleWrap = createEl('div', '');
          titleWrap.appendChild(createEl('h4', 'watchlist-company-name', company.name || company.slug));
          const subMeta = createEl('div', 'watchlist-company-meta');
          subMeta.appendChild(createEl('span', 'chip', WATCHLIST_ATS_LABELS[company.ats] || company.ats));
          if (company.board_token) {
            subMeta.appendChild(createEl('span', 'tabular', company.board_token));
          }
          titleWrap.appendChild(subMeta);
          head.appendChild(titleWrap);

          const badges = createEl('div', 'role-meta');
          if (Number(company.new_count || 0) > 0) {
            badges.appendChild(createEl('span', 'chip watchlist-badge-new tabular', `${company.new_count} new`));
          }
          if (company.priority === 'high') {
            badges.appendChild(createEl('span', 'chip watchlist-badge-high', 'High'));
          }
          badges.appendChild(createEl('span', 'chip tabular', `${company.applied_count || 0} applied`));
          badges.appendChild(createEl('span', 'chip tabular', `${company.open_count || 0} open`));
          head.appendChild(badges);
          card.appendChild(head);

          if (company.keyword_filter || company.last_scanned_at) {
            const detailMeta = createEl('div', 'watchlist-company-meta');
            if (company.keyword_filter) {
              detailMeta.appendChild(createEl('span', '', `Keywords: ${company.keyword_filter}`));
            }
            if (company.last_scanned_at) {
              detailMeta.appendChild(createEl('span', 'tabular', `Last scan: ${company.last_scanned_at}`));
            }
            card.appendChild(detailMeta);
          }

          if (company.notes) {
            card.appendChild(createEl('p', 'watchlist-company-notes', company.notes));
          }

          const controls = createEl('div', 'watchlist-company-controls');
          const leftCtrls = createEl('div', 'inline-actions');

          const toggleLabel = createEl('label', 'watchlist-toggle-label');
          const toggleInput = document.createElement('input');
          toggleInput.type = 'checkbox';
          toggleInput.checked = Boolean(company.watch_enabled);
          toggleInput.addEventListener('change', () => {
            patchWatchedCompany(company.id, { watch_enabled: toggleInput.checked });
          });
          toggleLabel.appendChild(toggleInput);
          toggleLabel.appendChild(createEl('span', '', company.watch_enabled ? 'Watching' : 'Paused'));
          leftCtrls.appendChild(toggleLabel);

          const prioSelect = createEl('select', 'watchlist-priority-select');
          prioSelect.setAttribute('aria-label', `Priority for ${company.name}`);
          for (const optVal of ['high', 'normal', 'low']) {
            const opt = document.createElement('option');
            opt.value = optVal;
            opt.textContent = optVal.charAt(0).toUpperCase() + optVal.slice(1);
            if (company.priority === optVal) opt.selected = true;
            prioSelect.appendChild(opt);
          }
          prioSelect.addEventListener('change', () => {
            patchWatchedCompany(company.id, { priority: prioSelect.value });
          });
          leftCtrls.appendChild(prioSelect);
          controls.appendChild(leftCtrls);

          const rightCtrls = createEl('div', 'inline-actions');
          if (company.careers_url && /^https?:\/\//i.test(company.careers_url)) {
            const boardLink = createEl('a', 'btn btn-sm btn-ghost', 'Board');
            boardLink.href = company.careers_url;
            boardLink.target = '_blank';
            boardLink.rel = 'noopener noreferrer';
            rightCtrls.appendChild(boardLink);
          }
          const scanning = state.watchlistScanningIds.has(company.id);
          const scanOneBtn = createEl('button', 'btn btn-sm', scanning ? 'Scanning…' : 'Scan');
          scanOneBtn.type = 'button';
          scanOneBtn.disabled = scanning || state.watchlistBusy;
          scanOneBtn.addEventListener('click', () => scanOneWatchedCompany(company));
          rightCtrls.appendChild(scanOneBtn);

          const confirming = state.watchlistDeleteConfirmId === company.id;
          const delBtn = createEl(
            'button',
            `btn btn-sm ${confirming ? 'btn-danger' : 'btn-ghost'}`,
            confirming ? 'Confirm Delete' : 'Remove'
          );
          delBtn.type = 'button';
          delBtn.addEventListener('click', () => deleteWatchedCompany(company));
          rightCtrls.appendChild(delBtn);

          controls.appendChild(rightCtrls);
          card.appendChild(controls);
          companiesList.appendChild(card);
        }
      }
    }
  }

  function bindWatchlistEvents() {
    $('watchlist-sync-btn')?.addEventListener('click', syncWatchlistFromApps);
    $('watchlist-scan-all-btn')?.addEventListener('click', scanAllWatchlist);
    $('watchlist-add-toggle')?.addEventListener('click', () => {
      state.watchlistCreateOpen = !state.watchlistCreateOpen;
      renderWatchlistView();
      if (state.watchlistCreateOpen) $('watchlist-new-name')?.focus();
    });
    $('watchlist-new-cancel')?.addEventListener('click', () => {
      state.watchlistCreateOpen = false;
      renderWatchlistView();
    });
    $('watchlist-create-form')?.addEventListener('submit', submitCreateWatchedCompany);
    $('watchlist-filter-pills')?.addEventListener('click', (e) => {
      const btn = e.target.closest('[data-watchlist-filter]');
      if (!btn) return;
      state.watchlistFilter = btn.dataset.watchlistFilter || 'all';
      renderWatchlistView();
    });
    $('watchlist-search')?.addEventListener('input', (e) => {
      state.watchlistSearch = e.target.value || '';
      renderWatchlistView();
    });
    $('watchlist-posting-filter')?.addEventListener('change', (e) => {
      state.watchlistPostingFilter = e.target.value || 'new';
      renderWatchlistView();
    });
  }

  function bindBrowserEvents() {
    state.browserScripts = [];
    state.browserBuiltin = null;
    state.browserSelectedId = null;
    state.browserLocked = false;
    state.browserAwaitingPage = false;
    state.browserViewportFrame = 0;
    const userAgent = $('browser-user-agent');
    if (userAgent) {
      const savedAgent = localStorage.getItem('huntos.browser.userAgent') || 'default';
      userAgent.value = [...userAgent.options].some((option) => option.value === savedAgent)
        ? savedAgent
        : 'default';
      userAgent.addEventListener('change', () => {
        applyBrowserUserAgent().catch((err) => {
          setBrowserStatus(err.message || 'Could not set the browser identity', true);
        });
      });
    }
    $('browser-nav-form').addEventListener('submit', openBrowserUrl);
    $('browser-script-form').addEventListener('submit', saveBrowserScript);
    $('browser-delete-script-btn').addEventListener('click', deleteBrowserScript);
    $('browser-new-script-btn').addEventListener('click', resetBrowserEditor);
    window.addEventListener('resize', scheduleBrowserViewport);
    document.addEventListener('scroll', scheduleBrowserViewport, true);
  }

  // --- Work Style Assessment -----------------------------------------------
  // Session generation, per-answer coaching, scoring, the consistency audit and role fit all run
  // in `hunt_domain::assessment` through the hunt-wasm `wsa*Json` exports. This view renders that
  // JSON and holds only the in-progress answers; `hunt serve` stores finished sessions.
  const WSA_CHOICES = ['most_like_left', 'more_like_left', 'more_like_right', 'most_like_right'];
  const WSA_SVG_NS = 'http://www.w3.org/2000/svg';
  const wsa = {
    guide: null,
    session: null, // { plan, items, mode, role, answers: (string|null)[], index }
    report: null,
    latestScores: null,
  };

  function wsaEngine() {
    const mod = rustEngine.status === 'active' ? rustEngine.module : null;
    return mod && typeof mod.wsaGuideJson === 'function' ? mod : null;
  }

  function wsaShowError(message) {
    const el = $('wsa-error');
    el.textContent = message || '';
    el.classList.toggle('hidden', !message);
  }

  function wsaCall(fn) {
    try {
      return fn();
    } catch (err) {
      wsaShowError(err?.message || String(err));
      return null;
    }
  }

  function wsaTraitLabel(id) {
    return wsa.guide?.traits.find((t) => t.id === id)?.label || id;
  }

  function wsaPrincipleLabel(id) {
    return wsa.guide?.principles.find((p) => p.id === id)?.label || id;
  }

  function wsaNewSeed() {
    return String(Math.floor(Date.now() / 1000));
  }

  async function wsaActivate() {
    await rustEngineReady;
    const mod = wsaEngine();
    if (!mod) {
      $('wsa-engine-pill').textContent = 'Rust engine unavailable';
      $('wsa-start-btn').disabled = true;
      wsaShowError(
        `The Work Style Assessment runs in the Rust WASM engine, which is not available (${rustEngine.reason || 'missing wsa exports'}). Rebuild it with scripts/build-wasm.sh.`
      );
      return;
    }
    $('wsa-engine-pill').textContent = `Rust engine v${rustEngine.version}`;
    if (!wsa.guide) {
      const guide = wsaCall(() => JSON.parse(mod.wsaGuideJson()));
      if (!guide) return;
      wsa.guide = guide;
      wsaRenderSetup();
      wsaRenderGuide();
    }
    wsaLoadHistory();
  }

  function wsaRenderSetup() {
    const g = wsa.guide;
    const presetSel = $('wsa-preset');
    presetSel.replaceChildren(
      ...g.presets.map((p) => {
        const opt = createEl('option', '', `${p.label} (${p.items} items)`);
        opt.value = p.id;
        return opt;
      })
    );
    const roleSel = $('wsa-role');
    roleSel.replaceChildren(
      ...g.roles.map((r) => {
        const opt = createEl('option', '', r.label);
        opt.value = r.id;
        return opt;
      })
    );
    $('wsa-seed').value = wsaNewSeed();
    const c = g.corpus;
    $('wsa-corpus-stats').textContent =
      `${c.items} original items · ${c.statements} statements · ${c.trait_pairs_covered} trait pairs, each repeated with flipped sides`;
    $('wsa-start-btn').disabled = false;
    wsaRefreshWeakOption();
  }

  function wsaRefreshWeakOption() {
    const opt = [...$('wsa-preset').options].find((o) => o.value === 'weak_trait_focus');
    const ready = Array.isArray(wsa.latestScores) && wsa.latestScores.length > 0;
    if (opt) opt.disabled = !ready;
    if (!ready && $('wsa-preset').value === 'weak_trait_focus') $('wsa-preset').value = 'quick_drill';
    const hint = $('wsa-weak-hint');
    hint.textContent = ready
      ? 'Weak-Trait Focus targets the lowest traits from your most recent completed session.'
      : 'Weak-Trait Focus unlocks after you complete a session.';
    hint.classList.remove('hidden');
  }

  function wsaRenderGuide() {
    const g = wsa.guide;
    $('wsa-guide-provenance').textContent = g.provenance.statement;
    $('wsa-guide-lp-link').href = g.provenance.leadership_principles_url;
    $('wsa-guide-citation').textContent = g.provenance.methodology_citation;
    const kinds = $('wsa-guide-kinds');
    kinds.replaceChildren();
    for (const k of g.pair_kinds) {
      kinds.append(createEl('dt', '', k.label), createEl('dd', '', k.explanation));
    }
    const traits = $('wsa-guide-traits');
    traits.replaceChildren();
    for (const t of g.traits) {
      const dd = createEl('dd', '', t.description);
      dd.append(
        createEl('span', 'wsa-guide-lps', `Leadership Principles: ${t.principles.map(wsaPrincipleLabel).join(', ')}`)
      );
      traits.append(createEl('dt', '', t.label), dd);
    }
  }

  function wsaOpenGuide() {
    $('wsa-guide-backdrop').classList.remove('hidden');
    $('wsa-guide-drawer').classList.remove('hidden');
    $('wsa-guide-btn').setAttribute('aria-expanded', 'true');
    $('wsa-guide-close').focus();
  }

  function wsaCloseGuide() {
    if ($('wsa-guide-drawer').classList.contains('hidden')) return;
    $('wsa-guide-backdrop').classList.add('hidden');
    $('wsa-guide-drawer').classList.add('hidden');
    $('wsa-guide-btn').setAttribute('aria-expanded', 'false');
    $('wsa-guide-btn').focus();
  }

  function wsaShowStage(stage) {
    $('wsa-setup').classList.toggle('hidden', stage !== 'setup');
    $('wsa-runner').classList.toggle('hidden', stage !== 'runner');
    $('wsa-results').classList.toggle('hidden', stage !== 'results');
  }

  function wsaStart() {
    const mod = wsaEngine();
    if (!mod) return;
    const preset = $('wsa-preset').value;
    const mode = document.querySelector('input[name="wsa-mode"]:checked')?.value || 'exam_simulation';
    const prior = preset === 'weak_trait_focus' && wsa.latestScores ? JSON.stringify(wsa.latestScores) : '[]';
    const started = wsaCall(() =>
      JSON.parse(mod.wsaStartSessionJson(preset, mode, $('wsa-seed').value.trim(), '[]', prior))
    );
    if (!started) return;
    wsaShowError('');
    wsa.session = {
      plan: started.plan,
      items: started.items,
      mode,
      role: $('wsa-role').value,
      answers: started.items.map(() => null),
      index: 0,
    };
    wsa.report = null;
    $('wsa-mode-label').textContent = mode === 'training' ? 'Training / Coach' : 'Exam Simulation';
    wsaShowStage('runner');
    wsaRenderQuestion();
    document.querySelector('input[name="wsa-choice"]')?.focus();
  }

  function wsaResponses(count) {
    const s = wsa.session;
    return s.items.slice(0, count).map((item, i) => ({ item_id: item.id, choice: s.answers[i] }));
  }

  function wsaRenderQuestion() {
    const s = wsa.session;
    const item = s.items[s.index];
    const total = s.items.length;
    const answered = s.answers.filter(Boolean).length;
    $('wsa-progress-label').textContent = `Question ${s.index + 1} of ${total}`;
    const bar = $('wsa-progress-bar');
    bar.setAttribute('aria-valuemax', String(total));
    bar.setAttribute('aria-valuenow', String(answered));
    bar.setAttribute('aria-valuetext', `${answered} of ${total} answered`);
    $('wsa-progress-fill').style.width = `${(answered / total) * 100}%`;
    $('wsa-left-text').textContent = item.left.text;
    $('wsa-right-text').textContent = item.right.text;
    document.querySelectorAll('input[name="wsa-choice"]').forEach((input) => {
      input.checked = input.value === s.answers[s.index];
    });
    $('wsa-back-btn').disabled = s.index === 0;
    $('wsa-next-btn').disabled = !s.answers[s.index];
    $('wsa-next-btn').textContent = s.index === total - 1 ? 'Finish' : 'Next';
    wsaRenderCoach();
  }

  function wsaChoose(choice) {
    const s = wsa.session;
    if (!s || !WSA_CHOICES.includes(choice)) return;
    s.answers[s.index] = choice;
    wsaRenderQuestion();
  }

  function wsaNext() {
    const s = wsa.session;
    if (!s || !s.answers[s.index]) return;
    if (s.index < s.items.length - 1) {
      s.index += 1;
      wsaRenderQuestion();
    } else {
      wsaFinish();
    }
  }

  function wsaBack() {
    const s = wsa.session;
    if (!s || s.index === 0) return;
    s.index -= 1;
    wsaRenderQuestion();
  }

  function wsaRenderCoach() {
    const s = wsa.session;
    const box = $('wsa-coach');
    const body = $('wsa-coach-body');
    body.replaceChildren();
    if (s.mode !== 'training' || !s.answers[s.index]) {
      box.classList.add('hidden');
      return;
    }
    const fb = wsaCall(() =>
      JSON.parse(wsaEngine().wsaFeedbackJson(JSON.stringify(wsaResponses(s.index + 1)), s.index))
    );
    if (!fb) return;
    body.append(wsaFeedbackView(fb));
    box.classList.remove('hidden');
  }

  function wsaSideView(side, which) {
    const card = createEl('div', `wsa-side${side.chosen ? ' is-chosen' : ''}`);
    const head = createEl('div', 'wsa-side-head');
    head.append(
      createEl('span', 'wsa-side-label', which),
      createEl('span', `chip wsa-polarity wsa-polarity-${side.polarity}`, side.polarity_label),
      createEl('span', `wsa-delta tabular${side.delta < 0 ? ' is-neg' : ''}`, `${side.delta > 0 ? '+' : ''}${side.delta}`)
    );
    card.append(head, createEl('p', 'wsa-side-text', side.text), createEl('p', 'wsa-side-trait', side.trait_label));
    return card;
  }

  function wsaFeedbackView(fb) {
    const wrap = createEl('div', 'wsa-feedback');
    const head = createEl('div', 'wsa-feedback-head');
    head.append(
      createEl('span', 'chip', `Q${fb.position} · ${fb.pair_kind_label}`),
      createEl('span', 'wsa-feedback-choice', `You chose: ${fb.choice_label}`)
    );
    const sides = createEl('div', 'wsa-sides');
    sides.append(wsaSideView(fb.left, 'Left'), wsaSideView(fb.right, 'Right'));
    wrap.append(head, sides);

    const why = createEl('div', 'wsa-feedback-section');
    why.append(
      createEl('h4', '', 'More vs Most for this pair'),
      createEl('p', '', fb.strength_note),
      createEl('p', 'card-desc', fb.pair_kind_explanation)
    );
    wrap.append(why);

    const conflicts = createEl('div', 'wsa-feedback-section');
    conflicts.append(createEl('h4', '', 'Consistency with earlier answers'));
    if (fb.conflicts.length === 0) {
      conflicts.append(createEl('p', 'wsa-ok', 'No conflict with earlier answers on this trait pair.'));
    } else {
      for (const c of fb.conflicts) conflicts.append(createEl('p', 'wsa-warn', c.explanation));
    }
    if (fb.negative_most_warning) conflicts.append(createEl('p', 'wsa-warn', fb.negative_most_warning));
    wrap.append(conflicts);

    const rationale = createEl('div', 'wsa-feedback-section');
    rationale.append(
      createEl('h4', '', 'Why this pair'),
      createEl('p', '', fb.rationale),
      createEl('p', 'wsa-tip', `Tip: ${fb.coaching_tip}`)
    );
    wrap.append(rationale);

    const lps = createEl('div', 'wsa-feedback-section');
    lps.append(createEl('h4', '', 'Related Leadership Principles'));
    const list = createEl('ul', 'wsa-lp-notes');
    for (const p of fb.principles) {
      const li = createEl('li');
      li.append(createEl('strong', '', p.label), document.createTextNode(` — ${p.summary}`));
      list.append(li);
    }
    lps.append(list);
    wrap.append(lps);
    return wrap;
  }

  function wsaFinish() {
    const s = wsa.session;
    const report = wsaCall(() =>
      JSON.parse(wsaEngine().wsaReportJson(JSON.stringify(wsaResponses(s.items.length)), s.role))
    );
    if (!report) return;
    wsa.report = report;
    wsa.latestScores = report.traits;
    wsaShowStage('results');
    wsaRenderResults();
    wsaSaveSession();
    $('wsa-results').scrollIntoView({ block: 'start' });
  }

  function wsaPositionOf(itemId) {
    const idx = wsa.session.items.findIndex((it) => it.id === itemId);
    return idx < 0 ? null : idx;
  }

  function wsaRenderResults() {
    const r = wsa.report;
    $('wsa-kpi-consistency').textContent = `${r.consistency.score}/100`;
    $('wsa-kpi-fit').textContent = `${r.role_fit.fit}/100`;
    $('wsa-kpi-answered').textContent = String(r.answered);
    wsaRenderTraitBars(r);
    wsaRenderRadar(r);

    const lpList = $('wsa-lp-list');
    lpList.replaceChildren();
    for (const lp of [...r.principles].sort((a, b) => b.score - a.score)) {
      const li = createEl('li', 'wsa-lp-row');
      const head = createEl('div', 'wsa-lp-head');
      head.append(createEl('span', 'wsa-lp-name', lp.label), createEl('span', 'tabular', String(lp.score)));
      const track = createEl('div', 'wsa-mini-track');
      const fill = createEl('div', 'wsa-mini-fill');
      fill.style.width = `${lp.score}%`;
      track.append(fill);
      li.append(head, track, createEl('p', 'card-desc', lp.summary));
      lpList.append(li);
    }

    $('wsa-audit-summary').textContent = r.consistency.summary;
    const audit = $('wsa-audit-list');
    audit.replaceChildren();
    if (r.consistency.findings.length === 0) {
      audit.append(createEl('li', 'wsa-ok', 'No reversals, cycles or negative "Most like me" answers.'));
    }
    for (const f of r.consistency.findings) audit.append(wsaFindingView(f));

    const fit = r.role_fit;
    $('wsa-role-summary').textContent =
      `${fit.label}: ${fit.within} of ${fit.measured} measured traits fall inside the target band (fit ${fit.fit}/100).`;
    const recs = $('wsa-role-recs');
    recs.replaceChildren();
    if (fit.recommendations.length === 0) {
      recs.append(createEl('li', 'wsa-ok', 'Every measured trait is inside the target band.'));
    }
    for (const rec of fit.recommendations) {
      const li = createEl('li', `wsa-rec wsa-rec-${rec.priority}`);
      const head = createEl('div', 'wsa-rec-head');
      head.append(createEl('span', 'chip', rec.priority), createEl('strong', '', rec.title));
      li.append(head, createEl('p', '', rec.detail));
      recs.append(li);
    }

    const debrief = $('wsa-debrief-list');
    debrief.replaceChildren();
    r.debrief.forEach((fb, i) => {
      const li = createEl('li');
      const btn = createEl('button', `wsa-debrief-btn${fb.conflicts.length || fb.negative_most_warning ? ' has-flag' : ''}`);
      btn.type = 'button';
      btn.dataset.position = String(i);
      btn.append(
        createEl('span', 'tabular', `Q${fb.position}`),
        createEl('span', 'wsa-debrief-kind', fb.pair_kind_label),
        createEl('span', 'wsa-debrief-choice', fb.choice_label)
      );
      if (fb.conflicts.length || fb.negative_most_warning) btn.append(createEl('span', 'wsa-flag', 'flagged'));
      li.append(btn);
      debrief.append(li);
    });
    $('wsa-debrief-detail').classList.add('hidden');
    $('wsa-provenance').textContent = `${r.provenance.statement} Methodology: ${r.provenance.methodology_citation}`;
  }

  function wsaCiteButton(position) {
    const btn = createEl('button', 'wsa-cite', `Q${position + 1}`);
    btn.type = 'button';
    btn.dataset.position = String(position);
    return btn;
  }

  function wsaFindingView(f) {
    const KIND = {
      direct_reversal: 'Direct reversal',
      transitivity_cycle: 'Transitivity cycle',
      negative_most_like_me: 'Negative "Most like me"',
    };
    const li = createEl('li', `wsa-finding wsa-finding-${f.severity || 'major'}`);
    const head = createEl('div', 'wsa-finding-head');
    head.append(createEl('strong', '', KIND[f.kind] || f.kind));
    if (f.severity) head.append(createEl('span', 'chip', f.severity));
    li.append(head, createEl('p', '', f.explanation));
    const positions = [];
    if (f.kind === 'direct_reversal') positions.push(f.earlier.position - 1, f.later.position - 1);
    else if (f.kind === 'negative_most_like_me') positions.push(f.citation.position - 1);
    else if (f.kind === 'transitivity_cycle') {
      for (const edge of f.edges) for (const id of edge.items) positions.push(wsaPositionOf(id));
    }
    const unique = [...new Set(positions.filter((p) => p !== null && p >= 0))].sort((a, b) => a - b);
    if (unique.length) {
      const cites = createEl('div', 'wsa-cites');
      cites.append(createEl('span', 'card-desc', 'Review: '), ...unique.map(wsaCiteButton));
      li.append(cites);
    }
    return li;
  }

  function wsaShowDebrief(index) {
    const fb = wsa.report?.debrief[index];
    if (!fb) return;
    const detail = $('wsa-debrief-detail');
    detail.replaceChildren(wsaFeedbackView(fb));
    detail.classList.remove('hidden');
    document.querySelectorAll('.wsa-debrief-btn').forEach((b) => {
      b.classList.toggle('is-active', b.dataset.position === String(index));
    });
    detail.scrollIntoView({ block: 'nearest' });
  }

  function wsaRenderTraitBars(r) {
    const bars = $('wsa-trait-bars');
    bars.replaceChildren();
    const gaps = new Map(r.role_fit.gaps.map((g) => [g.trait_id, g]));
    for (const t of r.traits) {
      const gap = gaps.get(t.trait_id);
      const row = createEl('div', 'wsa-bar-row');
      const head = createEl('div', 'wsa-bar-head');
      head.append(createEl('span', '', t.label), createEl('span', 'tabular', t.appearances ? String(t.score) : '—'));
      const track = createEl('div', 'wsa-bar-track');
      if (gap) {
        const band = createEl('div', 'wsa-bar-band');
        band.style.left = `${gap.band.min}%`;
        band.style.width = `${gap.band.max - gap.band.min}%`;
        band.title = `Target ${gap.band.min}–${gap.band.max}`;
        track.append(band);
      }
      const fill = createEl('div', `wsa-bar-fill wsa-status-${gap ? gap.status : 'unmeasured'}`);
      fill.style.width = `${t.score}%`;
      track.append(fill);
      const meta = gap
        ? `${gap.status === 'within' ? 'Within' : gap.status === 'below' ? 'Below' : gap.status === 'above' ? 'Above' : 'Not measured'} target ${gap.band.min}–${gap.band.max} · ${t.appearances} items`
        : `${t.appearances} items`;
      row.append(head, track, createEl('span', 'wsa-bar-meta card-desc', meta));
      bars.append(row);
    }
  }

  function wsaSvg(tag, attrs) {
    const node = document.createElementNS(WSA_SVG_NS, tag);
    for (const [k, v] of Object.entries(attrs || {})) node.setAttribute(k, String(v));
    return node;
  }

  function wsaRenderRadar(r) {
    const size = 320;
    const c = size / 2;
    const radius = 110;
    const n = r.traits.length;
    const point = (i, value) => {
      const angle = -Math.PI / 2 + (2 * Math.PI * i) / n;
      const d = (radius * value) / 100;
      return [c + d * Math.cos(angle), c + d * Math.sin(angle)];
    };
    const svg = wsaSvg('svg', {
      viewBox: `0 0 ${size} ${size}`,
      role: 'img',
      'aria-label': `Trait radar: ${r.traits.map((t) => `${t.label} ${t.score}`).join(', ')}`,
      class: 'wsa-radar-svg',
    });
    for (const ring of [25, 50, 75, 100]) {
      const pts = r.traits.map((_, i) => point(i, ring).join(',')).join(' ');
      svg.append(wsaSvg('polygon', { points: pts, class: 'wsa-radar-ring' }));
    }
    const gaps = new Map(r.role_fit.gaps.map((g) => [g.trait_id, g]));
    const bandPts = r.traits.map((t, i) => point(i, gaps.get(t.trait_id)?.band.min ?? 0).join(',')).join(' ');
    svg.append(wsaSvg('polygon', { points: bandPts, class: 'wsa-radar-band' }));
    r.traits.forEach((t, i) => {
      const [x, y] = point(i, 100);
      svg.append(wsaSvg('line', { x1: c, y1: c, x2: x, y2: y, class: 'wsa-radar-axis' }));
      const [lx, ly] = point(i, 124);
      const label = wsaSvg('text', {
        x: lx,
        y: ly,
        'text-anchor': Math.abs(lx - c) < 8 ? 'middle' : lx > c ? 'start' : 'end',
        'dominant-baseline': 'middle',
        class: 'wsa-radar-label',
      });
      label.textContent = t.label.split(' ')[0];
      svg.append(label);
    });
    const pts = r.traits.map((t, i) => point(i, t.score).join(',')).join(' ');
    svg.append(wsaSvg('polygon', { points: pts, class: 'wsa-radar-score' }));
    const legend = createEl('p', 'card-desc', 'Filled shape: your scores. Dashed outline: role band minimum.');
    $('wsa-radar').replaceChildren(svg, legend);
  }

  async function wsaSaveSession() {
    const status = $('wsa-save-status');
    if (state.mode !== 'local_live') {
      status.textContent = 'Not saved: start hunt serve to track progress in local SQLite.';
      return;
    }
    const s = wsa.session;
    status.textContent = 'Saving to local SQLite…';
    try {
      const resp = await fetch('/api/work-style/sessions', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ plan: s.plan, role: s.role, responses: wsaResponses(s.items.length) }),
      });
      const body = await resp.json().catch(() => ({}));
      if (!resp.ok) throw new Error(body.error || `HTTP ${resp.status}`);
      status.textContent = `Saved locally as ${body.session.id}.`;
      wsaLoadHistory();
    } catch (err) {
      status.textContent = `Save failed: ${err.message || err}`;
    }
  }

  async function wsaLoadHistory() {
    const note = $('wsa-history-note');
    const list = $('wsa-history-list');
    if (state.mode !== 'local_live') {
      note.textContent = 'Progress history is stored by hunt serve in local SQLite. In this static view, results stay in this tab.';
      list.replaceChildren();
      return;
    }
    try {
      const resp = await fetch('/api/work-style/sessions?limit=10', { cache: 'no-cache' });
      const body = await resp.json();
      if (!resp.ok) throw new Error(body.error || `HTTP ${resp.status}`);
      if (Array.isArray(body.latest_trait_scores) && body.latest_trait_scores.length) {
        wsa.latestScores = body.latest_trait_scores;
      }
      wsaRefreshWeakOption();
      note.textContent = body.sessions.length
        ? 'Most recent sessions, stored only in your local database.'
        : 'No saved sessions yet. Completed sessions are stored only in your local database.';
      list.replaceChildren(
        ...body.sessions.map((s) => {
          const li = createEl('li', 'wsa-history-row');
          li.append(
            createEl('span', 'tabular', (s.completed_at || s.created_at || '').slice(0, 16).replace('T', ' ')),
            createEl('span', '', `${s.preset.replace(/_/g, ' ')} · ${s.mode === 'training' ? 'training' : 'exam'}`),
            createEl('span', 'tabular', `${s.answered}/${s.total} answered`),
            createEl('span', 'tabular', s.consistency_score == null ? 'in progress' : `consistency ${s.consistency_score}`),
            createEl('span', 'tabular', s.role_fit_score == null ? '' : `fit ${s.role_fit_score}`)
          );
          return li;
        })
      );
    } catch (err) {
      note.textContent = `Could not load saved sessions: ${err.message || err}`;
    }
  }

  function wsaKeydown(e) {
    if (e.key === 'Escape' && !$('wsa-guide-drawer').classList.contains('hidden')) {
      wsaCloseGuide();
      return;
    }
    if (state.activeTab !== 'workstyle' || !wsa.session || $('wsa-runner').classList.contains('hidden')) return;
    if (!$('wsa-guide-drawer').classList.contains('hidden')) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const target = e.target;
    const tag = target?.tagName;
    if (tag === 'TEXTAREA' || tag === 'SELECT' || (tag === 'INPUT' && target.type !== 'radio') || target?.isContentEditable) return;
    if (e.key >= '1' && e.key <= '4') {
      e.preventDefault();
      wsaChoose(WSA_CHOICES[Number(e.key) - 1]);
      document.querySelector(`input[name="wsa-choice"][value="${WSA_CHOICES[Number(e.key) - 1]}"]`)?.focus();
    } else if (e.key === 'Enter' && tag !== 'BUTTON' && tag !== 'SUMMARY' && tag !== 'A') {
      e.preventDefault();
      wsaNext();
    } else if (e.key === 'Backspace') {
      e.preventDefault();
      wsaBack();
    }
  }

  function bindWorkStyleEvents() {
    $('wsa-start-btn').addEventListener('click', wsaStart);
    $('wsa-next-btn').addEventListener('click', wsaNext);
    $('wsa-back-btn').addEventListener('click', wsaBack);
    $('wsa-quit-btn').addEventListener('click', () => {
      wsa.session = null;
      wsaShowStage('setup');
    });
    $('wsa-restart-btn').addEventListener('click', () => {
      $('wsa-seed').value = wsaNewSeed();
      wsaShowStage('setup');
      wsaLoadHistory();
    });
    document.querySelectorAll('input[name="wsa-choice"]').forEach((input) => {
      input.addEventListener('change', () => wsaChoose(input.value));
    });
    $('wsa-guide-btn').addEventListener('click', wsaOpenGuide);
    $('wsa-guide-close').addEventListener('click', wsaCloseGuide);
    $('wsa-guide-backdrop').addEventListener('click', wsaCloseGuide);
    $('wsa-debrief-list').addEventListener('click', (e) => {
      const btn = e.target.closest('.wsa-debrief-btn');
      if (btn) wsaShowDebrief(Number(btn.dataset.position));
    });
    $('wsa-audit-list').addEventListener('click', (e) => {
      const btn = e.target.closest('.wsa-cite');
      if (btn) wsaShowDebrief(Number(btn.dataset.position));
    });
    document.addEventListener('keydown', wsaKeydown);
  }

  bindWorkStyleEvents();
  bindWatchlistEvents();
  bindEvents();
  restoreUiState();
  loadData();
})();
