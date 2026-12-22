import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import vm from 'node:vm';
import { spawn } from 'node:child_process';
import test from 'node:test';

const APP_DIR = path.resolve(import.meta.dirname, '..');
const HTML_PATH = path.join(APP_DIR, 'web', 'index.html');
const BIN_PATH = path.join(APP_DIR, 'target', 'debug', 'openmeeting');

function createMiniDom(html) {
  const elements = new Map();
  const makeEl = (id, tag = 'div') => ({
    id,
    tagName: tag.toUpperCase(),
    value: '',
    innerHTML: '',
    className: '',
    classList: {
      set: new Set(),
      add(c) { this.set.add(c); },
      remove(c) { this.set.delete(c); },
      toggle(c, force) {
        if (force === undefined) {
          if (this.set.has(c)) this.set.delete(c); else this.set.add(c);
        } else if (force) this.set.add(c); else this.set.delete(c);
      },
      contains(c) { return this.set.has(c); }
    },
    listeners: {},
    addEventListener(ev, fn) { (this.listeners[ev] ||= []).push(fn); },
    dispatch(ev, obj = {}) { (this.listeners[ev] || []).forEach(fn => fn({ target: this, ...obj })); },
  });

  // Register all static IDs present in index.html
  for (const m of html.matchAll(/id="([^"]+)"/g)) {
    elements.set(m[1], makeEl(m[1]));
  }
  const body = makeEl('body', 'body');

  const document = {
    body,
    getElementById(id) {
      if (!elements.has(id)) elements.set(id, makeEl(id));
      return elements.get(id);
    },
  };
  return { document, elements };
}

class RustIpcClient {
  constructor(dataDir) {
    this.proc = spawn(BIN_PATH, ['--ipc-stdio'], {
      env: { ...process.env, MEETNOTE_DATA_DIR: dataDir },
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    this.buf = '';
    this.waiters = [];
    this.proc.stdout.on('data', (chunk) => {
      this.buf += chunk.toString('utf8');
      let nl;
      while ((nl = this.buf.indexOf('\n')) !== -1) {
        const line = this.buf.slice(0, nl).trim();
        this.buf = this.buf.slice(nl + 1);
        if (!line) continue;
        const parsed = JSON.parse(line);
        const w = this.waiters.shift();
        if (w) w(parsed);
      }
    });
  }

  sendRaw(rawJson) {
    return new Promise((resolve) => {
      this.waiters.push(resolve);
      this.proc.stdin.write(rawJson + '\n');
    });
  }

  close() {
    this.proc.kill();
  }
}

function mountFrontend(ipcClient) {
  const html = fs.readFileSync(HTML_PATH, 'utf8');
  const scriptMatch = html.match(/<script>([\s\S]*)<\/script>/);
  assert.ok(scriptMatch, 'index.html must contain inline script');
  const { document } = createMiniDom(html);

  const sandbox = {
    window: {},
    document,
    console,
    setTimeout,
    clearTimeout,
    JSON,
    Map,
    Set,
    Promise,
    Number,
    String,
    Object,
    Array,
    Math,
  };
  sandbox.window = sandbox;
  sandbox.__meetnoteTestTransport = (msg) => {
    ipcClient.sendRaw(msg).then((resp) => sandbox.__meetnoteReceive(resp));
  };

  vm.createContext(sandbox);
  vm.runInContext(scriptMatch[1], sandbox);
  return { sandbox, document };
}

test('DOM + real Rust IPC end-to-end: Simple/Full persistence, 5 Settings tabs, CRUD, templates, export, import', async () => {
  assert.ok(fs.existsSync(BIN_PATH), `Expected compiled binary at ${BIN_PATH}`);
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'meetnote-dom-test-'));

  let ipc = new RustIpcClient(dataDir);
  let { sandbox, document } = mountFrontend(ipc);

  try {
    // 1. Bootstrap & verify default Simple mode branding, pill, and NO Pro sidebar navigation
    const rawHtml = fs.readFileSync(HTML_PATH, 'utf8');
    assert.ok(rawHtml.includes('<title>OpenMeeting</title>'), 'Document title must be OpenMeeting');
    assert.ok(rawHtml.includes('<span>Meetily</span>'), 'Visible sidebar brand must be Meetily Pro');

    const boot = await sandbox.callIpc('bootstrap', {});
    assert.equal(boot.ok, true);
    assert.equal(boot.snapshot.data.ui_mode, 'simple');

    // Verify corrected status-control pill wording (Ready / Record, not Notes Mode / New Note)
    const pillHtml = document.getElementById('floating-pill-slot').innerHTML;
    assert.ok(pillHtml.includes('Ready (Cmd+Shift+R)'), 'Pill must show Ready (Cmd+Shift+R)');
    assert.ok(pillHtml.includes('>Record<'), 'Pill button must read Record');
    assert.ok(!pillHtml.includes('Notes Mode'), 'Pill must not say Notes Mode');

    // Verify About modal shows OpenMeeting, version 1.11.2, MIT-rebuild line, attribution, and NO tool/generator names
    document.getElementById('btn-open-about').dispatch('click');
    const aboutHtml = document.getElementById('modal-slot').innerHTML;
    assert.ok(aboutHtml.includes('OpenMeeting'), 'About must show OpenMeeting');
    assert.ok(aboutHtml.includes('1.11.2'), 'About must display version 1.11.2');
    assert.ok(aboutHtml.includes('Rebuilt from the MIT-licensed Meetily (Zackriya Solutions) for more advanced customization'), 'About must show MIT-rebuild line');
    for (const title of ['From Meetily','Added in OpenMeeting','Adapted from Meetrium']) assert.ok(aboutHtml.includes(title));
    assert.ok(aboutHtml.includes('MIT Attribution'), 'About must show MIT attribution');
    assert.ok(aboutHtml.includes('ScreenCaptureKit') && aboutHtml.includes('Record Teams + Mic'), 'About must describe Teams capture scope');
    assert.ok(!aboutHtml.includes('Craft Anything'), 'About must not mention any build tool or generator');

    const navHtmlSimple = document.getElementById('sidebar-nav').innerHTML;
    assert.ok(navHtmlSimple.includes('Home'));
    assert.ok(!navHtmlSimple.includes('nav-pill'), 'Home must NOT show a count badge in Simple mode');
    assert.ok(!navHtmlSimple.includes('Speaker Profiles'), 'Simple mode must hide Speaker Profiles');
    assert.ok(!navHtmlSimple.includes('Integrations & API'), 'Simple mode must hide Integrations & API');

    const preview=vm.runInContext(`(()=>{
      const old=ui.snapshot;
      ui.snapshot={...old,is_recording:true,recording_meeting_id:old.data.meetings[0].id,
        mic_signal:true,includes_teams:true,live_preview:{teams_signal:true,lines:[{at:4,speaker:'Guest',text:'Test <caption>'}]}};
      const live=renderLivePage();
      ui.snapshot.paused=true;
      const paused=renderLivePage();
      ui.snapshot.mic_signal=false;
      const noMic=renderLivePage();
      ui.snapshot.teams_interrupted=true;
      const lost=renderLivePage();
      ui.snapshot=old;return [live,paused,noMic,lost];
    })()`,sandbox);
    assert.ok(preview[0].includes('Guest') && preview[0].includes('[00:04]') && preview[0].includes('Test &lt;caption&gt;'));
    assert.ok(preview[0].includes('Pause recording') && preview[1].includes('Resume recording'));
    assert.ok(preview[0].includes('Mic + Teams'));
    assert.ok(preview[0].includes('Edit speaker labels'));
    assert.ok(preview[2].includes('Waiting for microphone audio'));
    assert.ok(preview[3].includes('Teams capture interrupted'));
    // Verify Home is a distinct live/home workspace separate from Meeting Notes and includes the compact mode switcher
    const homeHtml = document.getElementById('main-content').innerHTML;
    assert.ok(homeHtml.includes('id="home-workspace"'), 'Default view must be distinct Home workspace');
    assert.ok(homeHtml.includes('id="home-mode-switcher"'), 'Home view must include Simple/Full mode switcher');
    const sidebarSwSimple = document.getElementById('sidebar-mode-switcher').innerHTML;
    assert.ok(sidebarSwSimple.includes('id="btn-sidebar-mode-simple"'), 'Sidebar must include Simple button');
    assert.ok(sidebarSwSimple.includes('id="btn-sidebar-mode-full"'), 'Sidebar must include Full button');
    assert.ok(sidebarSwSimple.includes('class="seg-btn active" id="btn-sidebar-mode-simple"'), 'Simple must be active initially');
    assert.ok(rawHtml.includes('Simple: the Meetily Pro v1.11.2 layout. Full: adds Speaker Profiles, Templates, Integrations &amp; API and Advanced settings.'), 'Sidebar switcher must have explanatory tooltip');

    // Click a meeting in Meeting Notes -> opens Meeting Detail with exact 'AI Summary' and 'Transcript' (no count) tabs
    await sandbox.selectMeeting(boot.snapshot.data.meetings[0].id);
    const detailHtml = document.getElementById('main-content').innerHTML;
    assert.ok(detailHtml.includes('>AI Summary<'), 'Meeting detail must show AI Summary tab');
    assert.ok(detailHtml.includes('>Transcript<'), 'Transcript tab must not include segment count');
    assert.ok(!detailHtml.includes('Transcript ('), 'Transcript tab must not have (N) suffix');

    assert.ok(detailHtml.includes('notes-bottom') && detailHtml.includes('Open recordings folder'));
    sandbox.openSpeakerReview();
    const review=document.getElementById('modal-slot').innerHTML;
    for(const label of ['Name your speakers','Re-run','Listen','Merge','Done']) assert.ok(review.includes(label));
    sandbox.openSpeakerReview(true);
    assert.ok(document.getElementById('modal-slot').innerHTML.includes('merge-target'));
    sandbox.closeSpeakerReview();
    // 2. Verify search input node stability (no caret loss)
    const searchInputBefore = document.getElementById('global-search-input');
    searchInputBefore.value = 'Sample';
    searchInputBefore.dispatch('input');
    assert.strictEqual(document.getElementById('global-search-input'), searchInputBefore);

    // 3. Verify all 5 Simple Settings tabs match Meetily Pro v1.11.2 verbatim & NO extra cards in Simple General
    for (const [tab, expectedList] of [
      ['general', [
        'Enable or disable notifications of start and end of meeting',
        'Recordings Location &amp; Data Management',
        'Move, copy, or delete your saved recordings.',
        'Open Folder',
        'Change Location…',
        'Copy to…',
        'Delete All Recordings',
        'Data Retention',
        'Automatically delete after',
      ]],
      ['recordings', [
        'Recording Settings',
        'Configure how your audio recordings are saved during meetings.',
        'Floating Recording Pill',
        'Start Recording Automatically',
        'Wait before starting:',
        '<span>3s</span><span>5 min</span>',
        'Stop Recording Automatically',
        'Wait before stopping:',
        '<span>10s</span><span>5 min</span>',
        'Save Audio Recordings',
        'Recording Start Notification',
        'Default Audio Devices',
        'Audio Devices',
      ]],
      ['transcription', [
        'Transcription Provider',
        'Lightning',
        'Recommended',
        'Real-time · Best for speed, great accuracy',
        'Compact',
        'Real-time · Smaller size',
        'Precise',
        '20x real-time · Higher accuracy',
        'for transcription',
      ]],
      ['summary', [
        'Auto Generating summary after meeting completion(Stopping)',
        'Summary Language',
        'Quick-switch options in the summary generator (max 5)',
        '+ Add language',
        'AI Provider',
        'Built-in AI',
        'Offline, no API key needed',
        'Hosted AI',
        'Configured cloud AI endpoint',
        'Custom',
        'OpenAI-compatible endpoint',
        'Ollama',
        'Claude',
        'OpenAI',
        'Groq',
        'OpenRouter',
        'About this provider',
        'Configure provider',
        'Summary Templates',
        'Standard Meeting Notes',
        'Standard Meeting Notes (Lean)',
        'Daily Standup',
        'Project Sync / Status Update',
        'Psychiatric Session Note (SOAP + AI Hybrid)',
        'Retrospective (Agile)',
        'Client / Sales Meeting',
      ]],
      ['pro', [
        'PRO Features',
        'Advanced features included with OpenMeeting',
        'Speaker Diarization',
        'Beta',
        'Meeting Detection',
        'Integrations',
        'Turn on',
        'License Key',
        'Current License Key',
        'Unlock to edit',
        'OpenMeeting features active',
        'Your PRO features are currently active',
        'Time Remaining',
        'Generated On',
        'Activated On',
        'Expires On',
        'Unlocked PRO Features:',
        'Free Tier Access:',
      ]],
    ]) {
      sandbox.openSettingsTab(tab);
      const html = document.getElementById('main-content').innerHTML;
      for (const expectedText of expectedList) {
        assert.ok(html.includes(expectedText), `Simple Settings tab '${tab}' missing '${expectedText}'`);
      }
      if (tab === 'general') {
        assert.ok(!html.includes('Interface Mode'), 'Simple General must NOT show Interface Mode card');
        assert.ok(!html.includes('Workspace Mode'), 'Simple General must NOT show Workspace Mode card');
      }
      if (tab === 'recordings') {
        for (const swId of ['sw-floating-pill', 'sw-auto-start', 'sw-auto-stop', 'sw-save-audio', 'sw-rec-start-notif']) {
          assert.ok(html.includes(`id="${swId}"`), `Recordings tab missing switch ${swId}`);
        }
        assert.ok(html.includes('role="switch"'), 'Recordings toggles must render as role="switch"');
      }
    }

    // 3.5 Aside-style Cloud AI Models page: Defaults, Providers, 0% real usage, overflow menu, + Connect flow, Summary sync
    sandbox.openModelsPage('OpenAI');
    const modelsHtml = document.getElementById('main-content').innerHTML;
    assert.ok(modelsHtml.includes('id="models-defaults-card"'), 'Models page must render Defaults card');
    assert.ok(modelsHtml.includes('Default model'), 'Models page must render Default model row');
    assert.ok(modelsHtml.includes('Light model'), 'Models page must render Light model row');
    assert.ok(modelsHtml.includes('Transcription model'), 'Models page must render Transcription model row');
    assert.ok(modelsHtml.includes('id="models-providers-list"'), 'Models page must render Providers list');
    for (const provName of ['Built-in AI', 'Ollama', 'Claude', 'OpenAI', 'Groq', 'OpenRouter', 'Custom']) {
      assert.ok(modelsHtml.includes(`data-provider-name="${provName}"`), `Models page must render row for ${provName}`);
    }
    assert.ok(modelsHtml.includes('Local GGUF Runtime (Offline)'), 'Built-in AI row must show local runtime label');
    assert.ok(modelsHtml.includes('http://localhost:11434'), 'Ollama row must show real endpoint');
    assert.ok(modelsHtml.includes('Not connected'), 'Unconnected providers must show truthful Not connected label');
    assert.ok(modelsHtml.includes('0%'), 'Providers must show 0% real usage (never invented)');
    assert.ok(modelsHtml.includes('id="btn-connect-provider"'), 'Models page must render + Connect button');

    // Open overflow menu for an UNCONNECTED provider (Claude) -> Configure enabled, Set as default & Set as light model disabled, NO Remove provider
    sandbox.toggleProviderMenu('prov-claude');
    const unconnectedMenuHtml = document.getElementById('main-content').innerHTML;
    assert.ok(unconnectedMenuHtml.includes('id="provider-menu-prov-claude"'), 'Unconnected provider overflow menu must open');
    assert.ok(unconnectedMenuHtml.includes('Configure'), 'Unconnected menu must offer Configure');
    assert.ok(unconnectedMenuHtml.includes('disabled onclick="ui.openProviderMenuId=null;callIpc(\'set_default_models\',{provider:\'Claude\''), 'Unconnected Set as default must be disabled');
    assert.ok(!unconnectedMenuHtml.includes("remove_provider',{id:'prov-claude'}"), 'Unconnected provider must NOT show Remove provider');

    // Verify + Connect opens the connect modal
    sandbox.openConnectProviderModal('OpenAI');
    assert.ok(document.getElementById('modal-slot').innerHTML.includes('id="connect-provider-modal"'), '+ Connect must open connect-provider-modal');

    // Connect a new OpenAI provider with an API key -> key stored in 0600 secrets, never leaked in snapshot
    const fakeKey = 'sk-test-round12-secret-998877';
    const connResp = await sandbox.callIpc('connect_provider', {
      provider: 'OpenAI',
      account_label: 'team@meetily.local',
      api_key: fakeKey,
      model: 'gpt-4o-mini',
    });
    assert.equal(connResp.ok, true);
    assert.ok(!JSON.stringify(connResp.snapshot).includes(fakeKey), 'Connected provider API key must NEVER appear in snapshot');
    const modelsAfterConnect = document.getElementById('main-content').innerHTML;
    assert.ok(modelsAfterConnect.includes('team@meetily.local'), 'Connected provider account label must render');

    // Open overflow menu for OpenAI provider -> must show Configure, Set as default, Set as light model, Remove provider
    sandbox.toggleProviderMenu(connResp.result.provider_id);
    const menuHtml = document.getElementById('main-content').innerHTML;
    assert.ok(menuHtml.includes('Configure'), 'Overflow menu must offer Configure');
    assert.ok(menuHtml.includes('Set as default'), 'Overflow menu must offer Set as default');
    assert.ok(menuHtml.includes('Set as light model'), 'Overflow menu must offer Set as light model');
    assert.ok(menuHtml.includes('Remove provider'), 'Overflow menu must offer Remove provider');

    // Set as default -> must sync with Settings > Summary AI Provider
    await sandbox.callIpc('set_default_models', { provider: 'OpenAI', default_model: 'gpt-4o-mini' });
    sandbox.openSettingsTab('summary');
    assert.ok(
      document.getElementById('main-content').innerHTML.includes('class="tier-card selected" data-summary-provider="OpenAI"'),
      'Setting OpenAI as default in Models page must select OpenAI in Settings > Summary'
    );

    // Switch back to Built-in AI and remove test provider so subsequent Local LLM tests run on Built-in AI
    await sandbox.callIpc('set_default_models', { provider: 'Built-in AI (Local LLM)', default_model: 'Qwen2.5-1.5B-Instruct-Q4_K_M.gguf' });
    await sandbox.callIpc('remove_provider', { id: connResp.result.provider_id });

    // 4. Change settings + switch to Full mode, verify sidebar & Settings sync, restart Rust IPC process, verify retained
    const fullResp = await sandbox.callIpc('set_ui_mode', { mode: 'full' });
    assert.ok(fullResp.message.includes('Full mode: Speaker Profiles, Templates, Integrations & API and Advanced settings are available'), 'Full mode toast must name added features');
    await sandbox.callIpc('update_general', { auto_delete_days: 30, notifications_enabled: false });
    await sandbox.callIpc('update_recordings', { auto_record_start_delay_seconds: 25, auto_record_end_delay_seconds: 90 });

    const navHtmlFull = document.getElementById('sidebar-nav').innerHTML;
    assert.ok(document.getElementById('app-brand-title').innerHTML.includes('OpenMeeting'), 'Full mode sidebar must show OpenMeeting');
    assert.ok(navHtmlFull.includes('Speaker Profiles'), 'Full mode must show Speaker Profiles');
    assert.ok(navHtmlFull.includes('Templates'), 'Full mode must show Templates');
    assert.ok(navHtmlFull.includes('Integrations & API'), 'Full mode must show Integrations & API');
    // Verify Settings path fields show paths under current user's home directory
    sandbox.openSettingsTab('transcription');
    const trPathsHtml = document.getElementById('main-content').innerHTML;
    assert.ok(trPathsHtml.includes(os.homedir()), 'Settings path fields must show paths under current user home directory');
    assert.ok(document.getElementById('sidebar-mode-switcher').innerHTML.includes('class="seg-btn active" id="btn-sidebar-mode-full"'), 'Sidebar switcher must highlight Full');
    sandbox.openSettingsTab('advanced');
    const settingsFullHtml = document.getElementById('main-content').innerHTML;
    assert.ok(settingsFullHtml.includes('Advanced'), 'Full mode Settings must show Advanced tab');
    assert.ok(settingsFullHtml.includes('class="seg-btn active" data-mode="full"'), 'Settings Advanced Workspace Mode control must stay in sync with sidebar switcher');

    // Toggle back to Simple and verify Pro entries + Advanced tab disappear and both controls stay in sync
    const simpleResp = await sandbox.callIpc('set_ui_mode', { mode: 'simple' });
    assert.ok(simpleResp.message.includes('Simple mode: Meetily Pro v1.11.2 layout'), 'Simple mode toast must describe layout');
    assert.ok(!document.getElementById('sidebar-nav').innerHTML.includes('Speaker Profiles'), 'Simple mode must remove Speaker Profiles');
    assert.ok(document.getElementById('sidebar-mode-switcher').innerHTML.includes('class="seg-btn active" id="btn-sidebar-mode-simple"'), 'Sidebar switcher must highlight Simple');
    sandbox.openSettingsTab('general');
    assert.ok(!document.getElementById('main-content').innerHTML.includes('data-settings-tab="advanced"'), 'Simple mode must hide Advanced tab');

    // Switch back to Full before restart persistence check
    await sandbox.callIpc('set_ui_mode', { mode: 'full' });

    // Simulate full app restart with a brand new Rust IPC process
    ipc.close();
    ipc = new RustIpcClient(dataDir);
    ({ sandbox, document } = mountFrontend(ipc));
    const reboot = await sandbox.callIpc('bootstrap', {});
    assert.equal(reboot.snapshot.data.ui_mode, 'full');
    assert.ok(document.getElementById('sidebar-mode-switcher').innerHTML.includes('class="seg-btn active" id="btn-sidebar-mode-full"'), 'Sidebar switcher must remain Full after reload');
    assert.equal(reboot.snapshot.data.general.auto_delete_days, 30);
    assert.equal(reboot.snapshot.data.general.notifications_enabled, false);
    assert.equal(reboot.snapshot.data.recordings.auto_record_start_delay_seconds, 25);
    assert.equal(reboot.snapshot.data.recordings.auto_record_end_delay_seconds, 90);

    // 5. Meeting create / rename / delete
    const created = await sandbox.callIpc('create_meeting', { title: 'DOM E2E Meeting' });
    const mid = created.result.meeting_id;
    assert.ok(mid);
    await sandbox.callIpc('rename_meeting', { id: mid, title: 'DOM E2E Meeting Renamed' });
    await sandbox.callIpc('add_transcript_segment', { meeting_id: mid, text: 'Decision: test paraket fuzzy match.' });

    // 6. Transcript speaker edit
    const assigned = await sandbox.callIpc('assign_segment_speaker', { meeting_id: mid, segment_id: 1, speaker_name: 'Maya Chen' });
    const meetingObj = assigned.snapshot.data.meetings.find(m => m.id === mid);
    assert.equal(meetingObj.title, 'DOM E2E Meeting Renamed');
    assert.equal(meetingObj.segments[0].speaker_name, 'Maya Chen');
    assert.ok(meetingObj.segments[0].text.includes('Parakeet'));

    // 7. Template selection, explicit deterministic fallback, and real Local LLM summary generation
    const sumDet = await sandbox.callIpc('generate_summary', {
      meeting_id: mid,
      template_id: 'standard_meeting',
      custom_prompt: 'Highlight security and compliance takeaways.',
      use_deterministic_fallback: true,
    });
    const detRec = sumDet.snapshot.data.meetings.find(m => m.id === mid).summary;
    assert.equal(detRec.is_deterministic_local, true);
    assert.equal(detRec.generation_source, 'Deterministic Local Summary');
    assert.ok(detRec.markdown.includes('## Key Decisions'));
    assert.ok(detRec.markdown.includes('Highlight security and compliance takeaways.'), 'Custom prompt must reach deterministic summary');

    // Settings > Summary UI checks (GGUF selector, llama readiness banner, provider states)
    sandbox.openSettingsTab('summary');
    const sumSettingsHtml = document.getElementById('main-content').innerHTML;
    assert.ok(sumSettingsHtml.includes('id="llama-readiness-banner"'), 'Summary settings must render llama readiness banner');
    assert.ok(sumSettingsHtml.includes('id="sel-summary-model"'), 'Summary settings must render GGUF model selector');
    assert.ok(sumSettingsHtml.includes('id="inp-llama-bin"'), 'Summary settings must render llama binary path input');
    assert.ok(sumSettingsHtml.includes('id="inp-llama-dir"'), 'Summary settings must render GGUF model dir input');
    assert.ok(sumSettingsHtml.includes('id="btn-download-gguf"'), 'Summary settings must render Download Model button');

    // Real Local LLM summary generation (if Qwen model & llama-cli are installed on this machine)
    if (sumDet.snapshot.llama?.status === 'ready') {
      const sumLlm = await sandbox.callIpc('generate_summary', {
        meeting_id: mid,
        template_id: 'standard_meeting',
      });
      assert.equal(sumLlm.ok, true, `Local LLM summary failed: ${sumLlm.error}`);
      const llmRec = sumLlm.snapshot.data.meetings.find(m => m.id === mid).summary;
      assert.equal(llmRec.is_deterministic_local, false);
      assert.equal(llmRec.generation_source, 'Local LLM');
      assert.ok(llmRec.markdown.includes('**Local LLM**'));
      assert.notEqual(llmRec.markdown, detRec.markdown);
    }

    // 7.5 Feature parity UI check: verify restored player, VU meters, confidence, Apply to all, custom prompt, collapsible sidebar, PDF/DOCX exports
    await sandbox.selectMeeting(mid);
    const fullMeetingHtml = document.getElementById('main-content').innerHTML;
    assert.ok(fullMeetingHtml.includes('id="btn-export-pdf"'), 'Export menu must offer PDF');
    assert.ok(fullMeetingHtml.includes('id="btn-export-docx"'), 'Export menu must offer DOCX');
    if (sumDet.snapshot.llama?.status === 'ready') {
      assert.ok(fullMeetingHtml.includes('id="summary-source-badge"'), 'Meeting header must show summary source badge');
      assert.ok(fullMeetingHtml.includes('Local LLM'), 'Meeting header badge must label Local LLM');
    }
    for (const [idOrText, label] of [
      ['id="meeting-audio-player"', 'Audio player bar'],
      ['id="audio-play-btn"', 'Audio play/pause button'],
      ['id="audio-seek-slider"', 'Audio seek slider'],
      ['id="audio-speed-btn"', 'Audio speed control'],
      ['id="vu-playback-bar"', 'Playback VU meter'],
      ['id="meeting-search-input"', 'Per-meeting line filter'],
      ['id="meeting-title-input"', 'In-meeting title rename'],
      ['id="meeting-custom-prompt"', 'Custom prompt field'],
      ['Apply to all', 'Apply speaker to all segments'],
      ['Verified', 'Verified speaker badge'],
      ['data-seg-confidence=', 'Per-segment confidence'],
      ['Re-transcribe', 'Re-transcribe button'],
      ['Copy Transcript', 'Copy Transcript button'],
      ['Copy Summary', 'Copy Summary button'],
    ]) {
      assert.ok(fullMeetingHtml.includes(idOrText), `Feature parity regression: missing ${label} (${idOrText})`);
    }
    assert.ok(rawHtml.includes('id="btn-collapse-sidebar"'), 'Feature parity regression: missing collapsible sidebar button');

    const sumStandup = await sandbox.callIpc('generate_summary', {
      meeting_id: mid,
      template_id: 'daily_standup',
      use_deterministic_fallback: true,
    });
    const mdStandup = sumStandup.snapshot.data.meetings.find(m => m.id === mid).summary.markdown;
    assert.ok(mdStandup.includes('## Yesterday'));
    assert.ok(mdStandup.includes('## Blockers'));

    // 8. Real export file creation (MD, PDF, DOCX)
    const exp = await sandbox.callIpc('export_meeting', { meeting_id: mid, format: 'md' });
    assert.equal(exp.ok, true);
    assert.ok(fs.existsSync(exp.result.path), 'Exported MD file must exist on disk');
    assert.ok(exp.result.size_bytes > 0, 'Exported MD must report non-zero byte size');
    const expText = fs.readFileSync(exp.result.path, 'utf8');

    const expPdf = await sandbox.callIpc('export_meeting', { meeting_id: mid, format: 'pdf' });
    assert.equal(expPdf.ok, true, `PDF export failed: ${expPdf.error}`);
    assert.ok(fs.existsSync(expPdf.result.path), 'Exported PDF file must exist on disk');
    assert.ok(expPdf.result.size_bytes > 100, 'Exported PDF must report real byte size');
    assert.equal(fs.readFileSync(expPdf.result.path).subarray(0, 4).toString(), '%PDF');

    const expDocx = await sandbox.callIpc('export_meeting', { meeting_id: mid, format: 'docx' });
    assert.equal(expDocx.ok, true, `DOCX export failed: ${expDocx.error}`);
    assert.ok(fs.existsSync(expDocx.result.path), 'Exported DOCX file must exist on disk');
    assert.ok(expDocx.result.size_bytes > 100, 'Exported DOCX must report real byte size');
    assert.equal(fs.readFileSync(expDocx.result.path).subarray(0, 2).toString(), 'PK');

    // 8.5 Real meeting detection panel, cpal device selector, and Speaker Diarization settings
    sandbox.openSettingsTab('transcription');
    const trHtml = document.getElementById('main-content').innerHTML;
    assert.ok(trHtml.includes('id="diarization-settings-card"'), 'Transcription settings must render Speaker Diarization card');
    assert.ok(trHtml.includes('id="diarization-readiness-banner"'), 'Diarization settings must render readiness banner');
    assert.ok(trHtml.includes('id="btn-download-diar-model"'), 'Diarization settings must render Download Diarization Model button');
    assert.ok(trHtml.includes('id="inp-diar-python"'), 'Diarization settings must render Python path input');
    assert.ok(trHtml.includes('id="inp-diar-model"'), 'Diarization settings must render ONNX model path input');
    assert.ok(trHtml.includes('id="inp-diar-threshold"'), 'Diarization settings must render similarity threshold input');

    sandbox.openSettingsTab('recordings');
    const recHtml = document.getElementById('main-content').innerHTML;
    assert.ok(recHtml.includes('id="meeting-detection-panel"'), 'Recordings settings must show real meeting detection panel');
    assert.ok(recHtml.includes('id="btn-poll-detection"'), 'Detection panel must offer Poll Now');
    assert.ok(recHtml.includes('value="" data-system-default="true"'));
    assert.ok(recHtml.includes('id="sel-mic-device"'), 'Recordings settings must show cpal mic device selector');
    assert.ok(!recHtml.includes('System Default Microphone'), 'Old placeholder mic name must not appear');
    const pollResp = await sandbox.callIpc('poll_meeting_detection', {});
    assert.equal(pollResp.ok, true);
    assert.ok(pollResp.snapshot.detection.last_checked_at, 'NSWorkspace detection must record last_checked_at');
    assert.ok(expText.includes('DOM E2E Meeting Renamed'));

    // 9. Real audio import: prefer installed real speech fixture sp_LDC93S1.wav for true Whisper transcript!
    const realFixture = path.join(os.homedir(), 'Library', 'Application Support', 'OpenMeeting', 'fixtures', 'sp_LDC93S1.wav');
    const sampleFile = fs.existsSync(realFixture) ? realFixture : path.join(dataDir, 'board_call.wav');
    if (!fs.existsSync(realFixture)) {
      const sr = 16000;
      const numSamples = Math.floor(sr * 1.5);
      const dataBytes = numSamples * 2;
      const buf = Buffer.alloc(44 + dataBytes);
      buf.write('RIFF', 0);
      buf.writeUInt32LE(36 + dataBytes, 4);
      buf.write('WAVEfmt ', 8);
      buf.writeUInt32LE(16, 16);
      buf.writeUInt16LE(1, 20);
      buf.writeUInt16LE(1, 22);
      buf.writeUInt32LE(sr, 24);
      buf.writeUInt32LE(sr * 2, 28);
      buf.writeUInt16LE(2, 32);
      buf.writeUInt16LE(16, 34);
      buf.write('data', 36);
      buf.writeUInt32LE(dataBytes, 40);
      fs.writeFileSync(sampleFile, buf);
    }
    const imp = await sandbox.callIpc('import_audio_file', { path: sampleFile });
    assert.equal(imp.ok, true);
    const impMeeting = imp.snapshot.data.meetings.find(m => m.id === imp.result.meeting_id);
    assert.ok(impMeeting.duration_seconds > 1.2, 'Probed duration must be > 1.2s');
    assert.ok(impMeeting.audio_url && impMeeting.audio_url.startsWith('http://127.0.0.1:'), 'Must have loopback audio URL');
    if (fs.existsSync(realFixture)) {
      const joined = impMeeting.segments.map(s => s.text).join(' ').toLowerCase();
      assert.ok(joined.includes('greasy wash water'), `Expected real Whisper sentence, got: ${joined}`);
    }
    await sandbox.selectMeeting(imp.result.meeting_id);
    assert.ok(document.getElementById('main-content').innerHTML.includes('<audio id="real-audio-el"'), 'Real <audio> element must render for imported meeting');

    const impCancel = await sandbox.callIpc('import_audio_file', { path: sampleFile, simulate_cancel: true });
    assert.equal(impCancel.snapshot.active_job.cancelled, true);

    // 9.5 License reveal/copy explicit IPC: never leaks into snapshot, reveals real key on explicit action
    const rawLicense = 'LOCAL-DOM-LICENSE-5511';
    const saveLic = await sandbox.callIpc('update_pro_config', { license_key: rawLicense });
    assert.equal(saveLic.ok, true);
    assert.ok(!JSON.stringify(saveLic.snapshot).includes(rawLicense), 'Raw license key must not leak in snapshot');
    sandbox.openSettingsTab('pro');
    const proHiddenHtml = document.getElementById('main-content').innerHTML;
    assert.ok(proHiddenHtml.includes('Markdown/PDF/DOCX/JSON/TXT Export'), 'PRO settings must list PDF and DOCX export formats');
    assert.ok(!proHiddenHtml.includes(rawLicense), 'Raw key must stay hidden before explicit Reveal');
    await sandbox.toggleRevealLicense();
    const proRevealedHtml = document.getElementById('main-content').innerHTML;
    assert.ok(proRevealedHtml.includes(rawLicense), 'Explicit Reveal must display the real stored key');

    // 10. Delete all meetings and verify zero-meeting empty state in Sidebar, Home, and Meeting Notes
    const allIds = (await sandbox.callIpc('bootstrap', {})).snapshot.data.meetings.map(m => m.id);
    for (const id of allIds) {
      await sandbox.callIpc('delete_meeting', { id });
    }
    const sidebarEmpty = document.getElementById('sidebar-meetings').innerHTML;
    assert.ok(sidebarEmpty.includes('sidebar-empty-state'), 'Sidebar must show empty state when 0 meetings');
    sandbox.setNav('home');
    assert.ok(document.getElementById('main-content').innerHTML.includes('home-empty-state'), 'Home must show empty state when 0 meetings');
    sandbox.setNav('meetings');
    assert.ok(document.getElementById('main-content').innerHTML.includes('meetings-empty-state'), 'Meeting Notes must show empty state when 0 meetings');
  } finally {
    ipc.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  }
});
