// The desktop tray opens this page in an Edge app window. Use only the
// serving loopback origin. The WebView2 host handles its own messages.
(() => {
  if (window.chrome?.webview || !window.argusSettings) return
  const ui = window.argusSettings
  const el = id => document.getElementById(id)
  const status = el('saveStatus')
  const pause = ms => new Promise(resolve => setTimeout(resolve, ms))
  let writes = Promise.resolve()
  let smokeTimer
  let revision = 0

  async function request(path, body) {
    const opts = body ? { method: 'POST', body: new URLSearchParams(body) } : {}
    const res = await fetch('/api/' + path, { ...opts, cache: 'no-store', signal: AbortSignal.timeout(4000) })
    if (!res.ok) throw new Error('Settings request failed')
    return res.json()
  }

  function render(state) {
    const s = state.settings
    ui.applySnapshot({
      online: true,
      theme: s.isle_theme,
      smoke_opacity: s.smoke_opacity / 100,
      stt_engine: s.stt.replace(/^sherpa:/, ''),
      wake_word: s.listen_mode === 'wake',
      screen_read: s.control_enabled,
      text_read: s.voice_enabled,
      tts_voice: s.tts_voice
    })
    const mic = el('micSelect')
    mic.replaceChildren(new Option('System default', ''))
    for (const device of state.inputs?.devices ?? []) {
      mic.add(new Option(device.name, device.id))
    }
    mic.value = s.input_device
    el('sidebarSubText').textContent = state.talk_keys
    el('quietStartupToggle').checked = s.visual.sound_effects
    el('turboModeToggle').checked = !!s.turbo_mode
    if (el('freeTierOnlyToggle')) el('freeTierOnlyToggle').checked = s.free_tier_only !== false
    el('fullscreenHideToggle').checked = s.visual.reduced_motion
    el('driveAllowed').checked = s.drive_allowed
    el('controlMode').querySelector('[value="drive"]').disabled = !s.drive_allowed
    el('speakToggle').checked = s.speak
    for (const [id, key] of Object.entries(fields)) {
      if (document.activeElement !== el(id)) el(id).value = s[key]
    }
    el('controlMode').value = s.mode
    el('listenMode').value = s.listen_mode
  }

  // A POST queues a native action. Observe its applied state before sending
  // the next change so rapid edits cannot overwrite each other's snapshots.
  function persist(key, value) {
    const id = ++revision
    status.textContent = 'Saving…'
    writes = writes.then(async () => {
      await request('settings', { [key]: value })
      const until = Date.now() + (key === 'drive_allowed' ? 30000 : 2500)
      do {
        const state = await request('state')
        const actual = state.settings[key] ?? state.settings.visual[key]
        if (String(actual) === String(value)) {
          if (revision === id) {
            render(state)
            status.textContent = 'Saved'
          }
          return
        }
        await pause(65)
      } while (Date.now() < until)
      throw new Error('Change was not applied')
    }).catch(async () => {
      if (revision !== id) return
      status.textContent = 'Could not save'
      document.activeElement?.blur()
      try { render(await request('state')) } catch { ui.applySnapshot({ online: false }) }
    })
  }

  async function diagnostics() {
    try {
      const before = await request('state')
      await request('voice-test', { test: 'probe' })
      for (let i = 0; i < 160; i++) {
        await pause(100)
        const view = await request('state')
        if (view.voice.request_id !== before.voice.request_id && ['completed', 'failed', 'cancelled'].includes(view.state)) {
          ui.applySnapshot({ type: 'diagnostics_result', summary: view.status })
          return
        }
      }
    } catch {}
    ui.applySnapshot({ type: 'diagnostics_result', summary: 'No response from the speech engine.' })
  }

  window.argusHost = ({ type, key, value }) => {
    if (type === 'run_diagnostics') return diagnostics()
    if (type === 'clear_conversation') {
      request('clear-history', {}).then(() => { status.textContent = 'History cleared' })
        .catch(() => { status.textContent = 'Could not clear history' })
      return
    }
    if (type !== 'setting_changed') return
    if (key === 'theme') return persist('isle_theme', value)
    if (key === 'smoke_opacity') {
      clearTimeout(smokeTimer)
      smokeTimer = setTimeout(() => persist('smoke_opacity', Math.round(100 * value)), 120)
      return
    }
    if (key === 'stt_engine') return persist('stt', 'sherpa:' + value)
    if (key === 'wake_word') return persist('listen_mode', value ? 'wake' : 'push')
    if (key === 'tts_voice') {
      persist('tts_engine', 'auto')
      return persist('tts_voice', value)
    }
    persist(key, value)
  }

  el('turboModeToggle').addEventListener('change', event => persist('turbo_mode', event.target.checked))
  if (el('freeTierOnlyToggle')) {
    el('freeTierOnlyToggle').addEventListener('change', event => persist('free_tier_only', event.target.checked))
  }
  const fields = {
    endpointMs: 'endpoint_ms', controlMode: 'mode', listenMode: 'listen_mode',
    modelSpec: 'model', fastModelSpec: 'fast_model', fallbackModelSpec: 'fallback_model'
  }
  for (const [id, key] of Object.entries(fields)) {
    el(id).addEventListener('change', event => {
      if (event.target.reportValidity()) persist(key, event.target.value.trim())
    })
  }
  // No desktop backend exists for the MCP previews, language bias or effort
  // presets. Never show an editable security setting that cannot be applied.
  for (const id of ['effortSegmented', 'keepAliveToggle', 'langSelect']) {
    el(id).closest('.row').remove()
  }
  for (const id of ['pwBlackoutToggle', 'hideShareToggle']) {
    el(id).checked = true
    el(id).disabled = true
  }
  el('modulesList').querySelectorAll('button,input').forEach(control => { control.disabled = true })
  el('modulesList').previousElementSibling.textContent = 'Dock icons · Preview'
  el('mcpStatusBadge').className = 'badge muted'
  el('mcpStatusBadge').textContent = 'Preview'
  request('state').then(state => {
    render(state)
    status.textContent = 'Ready'
  }).catch(() => {
    ui.applySnapshot({ online: false })
    status.textContent = 'Settings unavailable'
  })
  request('integrations').then(ui.applySnapshot).catch(() => { status.textContent = 'Status unavailable' })
})()
