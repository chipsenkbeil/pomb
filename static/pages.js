(function () {
  var pages = {};

  pages['login'] = function () {
    var button = document.getElementById('passkey-sign-in');
    var error = document.getElementById('passkey-error');
    button.addEventListener('click', function () {
      button.disabled = true;
      window.pombPasskey.attempt(error, 'Sign-in failed: ', function () {
        return window.pombPasskey.signIn().then(function (done) { location.assign(done.redirect); });
      }).then(function (signedIn) { button.disabled = signedIn; });
    });
  };

  pages['signup'] = function () {
    var form = document.getElementById('signup-form');
    var error = document.getElementById('passkey-error');
    form.addEventListener('submit', function (e) {
      e.preventDefault();
      var start = { handle: document.getElementById('signup-handle').value.trim() };
      if (form.dataset.invite) start.invite = form.dataset.invite;
      var finish = { name: document.getElementById('signup-passkey-name').value.trim() };
      window.pombPasskey.attempt(error, 'Sign-up failed: ', function () {
        return window.pombPasskey.register('/api/v1/auth/register/options', '/api/v1/auth/register', start, finish)
          .then(function (done) { window.pombPasskey.finish(form, done); });
      });
    });
  };

  pages['setup'] = function () {
    var form = document.getElementById('setup-form');
    var error = document.getElementById('passkey-error');
    form.addEventListener('submit', function (e) {
      e.preventDefault();
      var username = document.getElementById('setup-username');
      var start = username ? { username: username.value.trim() } : {};
      start.code = document.getElementById('setup-code').value.trim();
      var finish = { name: document.getElementById('setup-passkey-name').value.trim() };
      window.pombPasskey.attempt(error, 'Setup failed: ', function () {
        return window.pombPasskey.register('/api/v1/auth/setup/options', '/api/v1/auth/setup', start, finish)
          .then(function (done) { window.pombPasskey.finish(form, done); });
      });
    });
  };

  pages['recover'] = function () {
    var form = document.getElementById('recover-form');
    var error = document.getElementById('passkey-error');
    form.addEventListener('submit', function (e) {
      e.preventDefault();
      var start = {
        handle: document.getElementById('recover-handle').value.trim(),
        recovery_code: document.getElementById('recover-code').value.trim(),
      };
      var finish = { name: document.getElementById('recover-passkey-name').value.trim() };
      window.pombPasskey.attempt(error, 'Recovery failed: ', function () {
        return window.pombPasskey.register('/api/v1/auth/recover/options', '/api/v1/auth/recover', start, finish)
          .then(function (done) { window.pombPasskey.finish(form, done); });
      });
    });
  };

  pages['archived-boards'] = function () {
    var err = document.getElementById('archived-error');
    document.querySelectorAll('[data-unarchive]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        var id = btn.getAttribute('data-unarchive');
        btn.disabled = true;
        fetch('/api/boards/' + encodeURIComponent(id) + '/config', {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          credentials: 'same-origin',
          body: JSON.stringify({ archived: false }),
        })
          .then(function (r) {
            if (!r.ok) return r.text().then(function (t) { throw new Error(t || ('HTTP ' + r.status)); });
            var row = btn.closest('.archived-board-row');
            if (row) row.remove();
            if (!document.querySelector('.archived-board-row')) {
              document.getElementById('archived-table').hidden = true;
              document.getElementById('archived-empty').hidden = false;
            }
          })
          .catch(function (ex) {
            btn.disabled = false;
            err.textContent = 'Could not unarchive board: ' + ex.message;
            err.hidden = false;
          });
      });
    });
  };

  pages['questions'] = () => {
    const list = document.getElementById('questions-boards');
    const empty = document.getElementById('questions-empty');
    const err = document.getElementById('questions-error');

    const lock = (block, locked) => {
      block.querySelectorAll('button, input').forEach((control) => { control.disabled = locked; });
    };

    const leave = (block) => {
      const panel = block.closest('[data-question-panel]');
      const section = panel.closest('[data-questions-board]');
      panel.previousElementSibling.remove();
      panel.remove();
      if (section.querySelectorAll('[data-question-row]').length === 0) section.remove();
      if (!list.querySelector('[data-questions-board]')) empty.hidden = false;
    };

    const answer = (block, commentId, body) => {
      err.hidden = true;
      lock(block, true);
      return fetch('/api/tasks/' + encodeURIComponent(block.getAttribute('data-question-task')) + '/comments/' + encodeURIComponent(commentId) + '/answer', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify(body),
      }).then((r) => {
        if (!r.ok) throw new Error('HTTP ' + r.status);
        leave(block);
      }).catch((ex) => {
        lock(block, false);
        err.textContent = 'Could not save the answer: ' + ex.message;
        err.hidden = false;
      });
    };

    list.addEventListener('click', (e) => {
      const open = e.target.closest('[data-question-open]');
      if (open) {
        const panel = open.closest('tr').nextElementSibling;
        panel.hidden = !panel.hidden;
        open.setAttribute('aria-expanded', String(!panel.hidden));
        return;
      }
      const pick = e.target.closest('[data-question-choice]');
      if (!pick || pick.disabled) return;
      answer(pick.closest('.tm-question'), pick.getAttribute('data-question-comment'), { choice: Number(pick.getAttribute('data-question-choice')) });
    });

    list.addEventListener('submit', (e) => {
      const form = e.target.closest('[data-question-form]');
      if (!form) return;
      e.preventDefault();
      const text = form.querySelector('[data-question-other]').value.trim();
      if (!text) return;
      answer(form.closest('.tm-question'), form.getAttribute('data-question-form'), { other: text });
    });
  };

  pages['admin'] = function () {
    var panes = document.querySelectorAll('.settings-pane');
    var navItems = document.querySelectorAll('.bshell-nav-item');
    function showPane() {
      var id = location.hash.slice(1);
      var known = false;
      panes.forEach(function (p) { if (p.id === id) known = true; });
      if (!known) id = 'accounts';
      panes.forEach(function (p) { p.hidden = p.id !== id; });
      navItems.forEach(function (a) { a.classList.toggle('bshell-nav-active', a.dataset.pane === id); });
    }
    window.addEventListener('hashchange', showPane);
    showPane();
    function jsonRequest(method, url, body) {
      return window.pombPasskey.fetch(url, {
        method: method,
        headers: { 'Content-Type': 'application/json' },
        body: body === undefined ? undefined : JSON.stringify(body),
      }).then(function (r) {
        if (!r.ok) return r.text().then(function (t) { throw new Error(t || ('HTTP ' + r.status)); });
        return r.json();
      });
    }
    function failed(element, prefix) {
      return function (ex) { element.textContent = prefix + ex.message; element.hidden = false; };
    }
    function reloadAt(pane) { location.hash = pane; location.reload(); }
    var accountError = document.getElementById('account-error');
    function accountRequest(method, url) {
      accountError.hidden = true;
      jsonRequest(method, url)
        .then(function () { reloadAt('accounts'); })
        .catch(failed(accountError, 'Could not change the account: '));
    }
    document.querySelectorAll('.account-action').forEach(function (btn) {
      btn.addEventListener('click', function () {
        var url = '/api/v1/admin/accounts/' + encodeURIComponent(btn.dataset.id) + '/' + btn.dataset.action;
        if (btn.dataset.action !== 'suspend') {
          accountRequest('POST', url);
          return;
        }
        confirmThen('Suspend account',
          'Suspend "' + btn.dataset.handle + '"? It is signed out, its tokens stop working until you unsuspend it, and its boards stay.',
          'Suspend', function () { accountRequest('POST', url); });
      });
    });
    document.querySelectorAll('.account-delete').forEach(function (btn) {
      btn.addEventListener('click', function () {
        confirmThen('Delete account',
          'Delete "' + btn.dataset.handle + '" and everything it owns? This cannot be undone.',
          'Delete', function () {
            accountRequest('DELETE', '/api/v1/admin/accounts/' + encodeURIComponent(btn.dataset.id));
          });
      });
    });
    var registrationForm = document.getElementById('registration-form');
    var registrationError = document.getElementById('registration-error');
    var limitsForm = document.getElementById('limits-form');
    var limitsError = document.getElementById('limits-error');
    var pruningForm = document.getElementById('pruning-form');
    var pruningError = document.getElementById('pruning-error');
    function limitValue(name) {
      var raw = limitsForm.elements[name].value.trim();
      return raw === '' ? null : parseInt(raw, 10);
    }
    var stored = JSON.parse(limitsForm.dataset.settings);
    function limitsSection() {
      return {
        quotas: {
          boards_per_account: limitValue('boards_per_account'),
          tasks_per_board: limitValue('tasks_per_board'),
          comments_per_task: limitValue('comments_per_task'),
          attachments_per_task: limitValue('attachments_per_task'),
          subtasks_per_task: limitValue('subtasks_per_task'),
          templates_per_account: limitValue('templates_per_account'),
          stored_mib_per_account: limitValue('stored_mib_per_account'),
          stored_mib_per_board: limitValue('stored_mib_per_board'),
          columns_per_board: limitValue('columns_per_board'),
          swimlanes_per_board: limitValue('swimlanes_per_board'),
          fields_per_board: limitValue('fields_per_board'),
          time_entries_per_account: limitValue('time_entries_per_account'),
        },
        limits: {
          token_burst: limitValue('token_burst'),
          token_per_second: limitValue('token_per_second'),
          account_burst: limitValue('account_burst'),
          account_per_second: limitValue('account_per_second'),
          ip_per_minute: limitValue('ip_per_minute'),
        },
        disk: {
          max_database_mib: limitValue('max_database_mib'),
          min_free_mib: limitValue('min_free_mib'),
          max_attachment_mib: limitValue('max_attachment_mib'),
        },
        send_floor_kib: limitValue('send_floor_kib'),
      };
    }
    function saveSettings(section, pane, errorElement, prefix) {
      errorElement.hidden = true;
      jsonRequest('PUT', '/api/v1/admin/settings', Object.assign({}, stored, section))
        .then(function () { reloadAt(pane); })
        .catch(failed(errorElement, prefix));
    }
    registrationForm.addEventListener('submit', function (e) {
      e.preventDefault();
      saveSettings({
        registration: registrationForm.querySelector('input[name="registration"]:checked').value,
        pending_cap: parseInt(document.getElementById('pending-cap').value, 10),
      }, 'registration', registrationError, 'Could not save registration: ');
    });
    var tipsForm = document.getElementById('tips-form');
    var tipsError = document.getElementById('tips-error');
    tipsForm.addEventListener('submit', function (e) {
      e.preventDefault();
      saveSettings({
        disable_tips: tipsForm.elements.disable_tips.checked,
      }, 'tips', tipsError, 'Could not save the tips setting: ');
    });
    limitsForm.addEventListener('submit', function (e) {
      e.preventDefault();
      saveSettings(limitsSection(), 'limits', limitsError, 'Could not save limits: ');
    });
    pruningForm.addEventListener('submit', function (e) {
      e.preventDefault();
      saveSettings({
        prune: {
          enabled: pruningForm.elements.prune_enabled.checked,
          inactive_days: parseInt(pruningForm.elements.inactive_days.value, 10),
          warning_days: parseInt(pruningForm.elements.warning_days.value, 10),
        },
      }, 'pruning', pruningError, 'Could not save the unused-board settings: ');
    });
    var inviteForm = document.getElementById('invite-create-form');
    var inviteError = document.getElementById('invite-error');
    inviteForm.addEventListener('submit', function (e) {
      e.preventDefault();
      inviteError.hidden = true;
      jsonRequest('POST', '/api/v1/admin/invites', {
        expires_in_days: parseInt(document.getElementById('invite-expiry').value, 10),
      }).then(function (data) {
        document.getElementById('invite-created-value').textContent = data.url;
        document.getElementById('invite-created').hidden = false;
      }).catch(failed(inviteError, 'Could not create an invite: '));
    });
    document.querySelectorAll('.invite-revoke').forEach(function (btn) {
      btn.addEventListener('click', function () {
        confirmThen('Revoke invite', 'Revoke this invite link? It will no longer create an account.',
          'Revoke', function () {
            inviteError.hidden = true;
            jsonRequest('DELETE', '/api/v1/admin/invites/' + encodeURIComponent(btn.dataset.id))
              .then(function () { reloadAt('invites'); })
              .catch(failed(inviteError, 'Could not revoke the invite: '));
          });
      });
    });
  };

  pages['device'] = function () {
    var form = document.getElementById('device-approve');
    if (!form) return;
    var error = document.getElementById('device-error');
    var pickerBox = document.getElementById('device-picker');
    var requested = pickerBox.dataset.requested.split(',');
    var boardPicker = mountBoardPicker(document.getElementById('device-boards'));
    const defaultHours = Number(pickerBox.dataset.expiryHours);
    const maxHours = Number(pickerBox.dataset.maxHours);
    const expiryMenu = mountChoiceMenu(document.getElementById('device-expiry'), defaultHours, TokenForm.deviceExpiryChoices(Number(pickerBox.dataset.requestedHours), defaultHours, maxHours));
    var catalog = [];
    var picker = null;
    const forGrants = pickerBox.dataset.grants === '1';
    if (!forGrants) {
      loadJson('/api/v1/agent-roles')
        .catch(function () { return []; })
        .then(function (roles) {
          return loadJson('/api/v1/auth/permissions').then(function (all) {
            catalog = TokenForm.deviceCatalog(all, requested);
            picker = mountPermissionPicker(pickerBox, catalog, TokenForm.deviceRoles(all, roles, requested), { requested: requested });
            picker.start(requested, pickerBox.dataset.role || null);
          });
        })
        .catch(function (ex) { pickerBox.textContent = 'Could not load permissions: ' + ex.message; });
    }
    loadJson('/api/boards')
      .then((boards) => {
        const owners = pickerBox.dataset.boardOwners ? JSON.parse(pickerBox.dataset.boardOwners) : {};
        boardPicker.setBoards(TokenForm.deviceBoards(boards, pickerBox.dataset.boardIds, owners));
      })
      .catch(function (ex) { error.textContent = 'Could not load boards: ' + ex.message; error.hidden = false; });
    var edit = document.getElementById('device-edit');
    var toggle = document.getElementById('device-edit-toggle');
    if (toggle) toggle.addEventListener('click', function () {
      edit.hidden = !edit.hidden;
      toggle.setAttribute('aria-expanded', String(!edit.hidden));
    });
    form.addEventListener('submit', function (e) {
      e.preventDefault();
      window.pombPasskey.attempt(error, 'Could not approve: ', function () {
        if (!forGrants && !picker) throw new Error('the permissions have not loaded');
        var chosen = boardPicker.value();
        const issuesRoots = Boolean(form.elements.issues_roots && form.elements.issues_roots.checked);
        var fields = forGrants ? TokenForm.deviceGrantFields({
          userCode: form.elements.user_code.value,
          boards: chosen,
          expiryHours: expiryMenu.value(),
          issuesRoots: issuesRoots,
        }) : TokenForm.deviceFields(catalog, {
          userCode: form.elements.user_code.value,
          ticked: picker.held(),
          roleId: picker.roleId(),
          boards: chosen,
          expiryHours: expiryMenu.value(),
          issuesRoots: issuesRoots,
        });
        if (!forGrants && !fields.some(function (field) { return field[0] === 'permissions'; })) throw new Error('tick at least one permission');
        if (chosen !== null && !chosen.length) throw new Error('pick at least one board');
        return window.pombPasskey.fetch('/device/approve', {
          method: 'POST',
          body: new URLSearchParams(fields),
        }).then(function (r) {
          return r.text().then(function (text) {
            var page = new DOMParser().parseFromString(text, 'text/html').querySelector('main');
            if (!page) throw new Error(text || ('HTTP ' + r.status));
            document.querySelector('main').replaceWith(page);
          });
        });
      }, false);
    });
  };

  const NAME_MAX_CHARS = 100;

  const copyLeftOutText = (count) => {
    if (!count) return '';
    return `${count} ${count === 1 ? 'task was' : 'tasks were'} left out of the copy`;
  };

  pages['new-board'] = function () {
    'use strict';
    var CREATE_FAILED = 'Could not create the board.';
    function showError(msg) {
      var el = document.getElementById('nb-error');
      el.textContent = msg;
      el.hidden = false;
    }
    var copyRadio = document.getElementById('nb-copy-radio');
    var copyFields = document.getElementById('nb-copy-fields');
    var copyBoard = document.getElementById('nb-copy-board');
    var copyName = document.getElementById('nb-copy-name');
    var copyTasks = document.getElementById('nb-copy-tasks');
    function copyNameFor() {
      var option = copyBoard.options[copyBoard.selectedIndex];
      return option ? option.textContent + ' copy' : '';
    }
    if (copyRadio) {
      var radios = document.querySelectorAll('input[name="template_id"]');
      Array.prototype.forEach.call(radios, function (radio) {
        radio.addEventListener('change', function () {
          copyFields.hidden = !copyRadio.checked;
          if (copyRadio.checked && !copyName.value) {
            copyName.value = document.getElementById('nb-name').value.trim() || copyNameFor();
          }
        });
      });
      let filledName = '';
      copyBoard.addEventListener('change', () => {
        if (!copyName.value.trim() || copyName.value === filledName) {
          filledName = copyNameFor();
          copyName.value = filledName;
        }
      });
    }
    var selected = document.getElementById('nb-selected');
    function showSelected() {
      var picked = document.querySelector('input[name="template_id"]:checked');
      var title = picked && picked.closest('.nb-card').querySelector('strong');
      selected.textContent = title ? 'Selected layout: ' + title.textContent : '';
    }
    Array.prototype.forEach.call(document.querySelectorAll('input[name="template_id"]'), function (radio) {
      radio.addEventListener('change', showSelected);
    });
    showSelected();
    var chips = document.querySelectorAll('[data-nb-chip]');
    Array.prototype.forEach.call(chips, function (chip) {
      chip.addEventListener('click', function () {
        var wanted = chip.getAttribute('data-nb-chip');
        Array.prototype.forEach.call(chips, function (other) {
          other.classList.toggle('nb-chip-on', other === chip);
        });
        Array.prototype.forEach.call(document.querySelectorAll('[data-nb-panel]'), function (panel) {
          panel.hidden = wanted !== '' && panel.getAttribute('data-nb-panel') !== wanted;
        });
      });
    });
    const makingDashboard = () => {
      const picked = document.querySelector('input[name="nb-type"]:checked');
      return !!picked && picked.value === WIZARD_TYPE.DASHBOARD;
    };
    const wizard = wireCreateWizard({ makingDashboard, copyRadio, copyName, showError });
    const showType = () => {
      const dashboard = makingDashboard();
      document.getElementById('nb-board-options').hidden = dashboard;
      document.getElementById('nb-name-label').textContent = dashboard ? 'Dashboard name' : 'Board name';
      document.getElementById('nb-create').textContent = dashboard ? 'Create dashboard' : 'Create board';
      wizard.show();
    };
    document.querySelectorAll('input[name="nb-type"]').forEach((radio) => {
      radio.addEventListener('change', showType);
    });
    showType();
    const createDashboard = () => {
      const name = document.getElementById('nb-name').value.trim();
      if (!name) { showError('Dashboard name is required.'); return; }
      if (Array.from(name).length > NAME_MAX_CHARS) { showError('Dashboard name must be 1-100 characters.'); return; }
      fetch('/api/dashboards', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
        body: JSON.stringify({ name }),
      }).then((res) => {
        if (res.ok) return res.json();
        return res.text().then((text) => {
          let message = '';
          try { message = JSON.parse(text).message || ''; } catch (ignored) { message = ''; }
          showError(message || 'Could not create the dashboard.');
          return null;
        });
      }).then((data) => {
        if (data && data.id) window.location.href = `/d/${encodeURIComponent(data.id)}`;
      }).catch(() => { showError('Could not create the dashboard.'); });
    };
    document.getElementById('nb-create').addEventListener('click', function () {
      if (makingDashboard()) { createDashboard(); return; }
      var copying = !!copyRadio && copyRadio.checked;
      var name = (copying ? copyName : document.getElementById('nb-name')).value.trim();
      if (!name) { showError(copying ? 'Name of copy is required.' : 'Board name is required.'); return; }

      // Count characters as the server does, not UTF-16 units.
      if (Array.from(name).length > NAME_MAX_CHARS) { showError('Board name must be 1-100 characters.'); return; }
      var picked = document.querySelector('input[name="template_id"]:checked');
      var templateId = picked && picked.value ? picked.value : null;
      var payload = { name: name, template_id: templateId };
      if (copying) {
        payload = {
          name: name,
          copy_board_id: copyBoard.value,
          copy_tasks: copyTasks.checked,
        };
      }
      window.WipGuard.run((force) => fetch('/api/boards', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
        body: JSON.stringify(window.WipGuard.withForce(payload, force)),
      }), 'Copy anyway').then(function (res) {
        if (res === null) return null;
        if (res.ok) return res.json();
        return res.text().then(function (text) {
          var message = '';
          try { message = JSON.parse(text).message || ''; } catch (ignored) { message = ''; }
          showError(message || CREATE_FAILED);
          return null;
        });
      }).then(function (data) {
        if (!data || !data.id) return;
        const href = `/b/${encodeURIComponent(data.id)}`;
        const leftOut = copyLeftOutText(data.tasks_left_out);
        if (!leftOut) { window.location.href = href; return; }
        document.getElementById('nb-error').hidden = true;
        document.getElementById('nb-create').disabled = true;
        document.getElementById('nb-notice-text').textContent = `${leftOut}. `;
        document.getElementById('nb-notice-link').href = href;
        document.getElementById('nb-notice').hidden = false;
      }).catch(function () { showError(CREATE_FAILED); });
    });
    document.getElementById('nb-name').addEventListener('keydown', function (e) {
      if (e.key !== 'Enter') return;
      wizard.advance();
    });

    var importButton = document.getElementById('nb-import');
    var importError = document.getElementById('nb-import-error');
    function failImport(msg) {
      importError.textContent = msg;
      importError.hidden = false;
      importButton.disabled = false;
    }

    function refusalText(text, status) {
      var message = text;
      try { message = JSON.parse(text).message || text; } catch (ignored) { message = text; }
      return message || ('HTTP ' + status);
    }
    importButton.addEventListener('click', function () {
      var file = document.getElementById('nb-import-file').files[0];
      importError.hidden = true;
      if (!file) { failImport('Choose a board archive first.'); return; }
      importButton.disabled = true;
      fetch('/api/boards/import', {
        method: 'POST',
        headers: { 'Content-Type': 'application/gzip' },
        body: file,
      }).then(function (res) {
        if (res.ok) return res.json();
        return res.text().then(function (text) { throw new Error(refusalText(text, res.status)); });
      }).then(function (data) {
        if (data && data.id) window.location.href = '/b/' + encodeURIComponent(data.id);
      }).catch(function (ex) { failImport('Could not import the board: ' + ex.message); });
    });
  };

  pages['new-board-templates'] = function () {
    'use strict';
    var pendingTemplateId = null;
    let pendingButton = null;

    // This page keeps its own copy of the error helper.
    function showError(msg) {
      var el = document.getElementById('nb-error');
      el.textContent = msg;
      el.hidden = false;
    }
    function closeTplDialog() {
      document.getElementById('tpl-confirm-dialog').hidden = true;
      pendingTemplateId = null;
      pendingButton = null;
    }

    // Drop the deleted card, fall back to Simple and tidy an emptied panel.
    const removeTemplateCard = (btn) => {
      const card = btn.closest('.nb-card');
      const panel = card.closest('.nb-panel');
      const radio = card.querySelector('input[type="radio"]');
      const wasSelected = radio && radio.checked;
      card.remove();
      document.getElementById('nb-error').hidden = true;
      if (wasSelected) {
        const simple = document.getElementById('nb-simple-radio');
        simple.checked = true;
        simple.dispatchEvent(new Event('change', { bubbles: true }));
      }
      if (panel.querySelector('.nb-card')) return;
      const label = panel.getAttribute('data-nb-panel');
      let chip = null;
      let all = null;
      document.querySelectorAll('[data-nb-chip]').forEach((c) => {
        const name = c.getAttribute('data-nb-chip');
        if (name === label) chip = c;
        if (name === '') all = c;
      });
      const wasOn = chip && chip.classList.contains('nb-chip-on');
      panel.remove();
      if (chip) chip.remove();
      if (wasOn && all) all.click();
    };
    document.querySelectorAll('[data-close-tpl-dialog]').forEach(function (btn) {
      btn.addEventListener('click', closeTplDialog);
    });
    document.getElementById('tpl-confirm-dialog').addEventListener('click', function (e) {
      if (e.target === this) closeTplDialog();
    });
    document.getElementById('tpl-confirm-ok').addEventListener('click', function () {
      var id = pendingTemplateId;
      const btn = pendingButton;
      closeTplDialog();
      if (!id) return;
      fetch('/api/templates/' + encodeURIComponent(id), { method: 'DELETE' })
        .then(function (res) {
          if (res.ok) removeTemplateCard(btn);
          else showError('Could not delete the template.');
        })
        .catch(function () { showError('Could not delete the template.'); });
    });

    // Wire the delete buttons to open the dialog instead of window.confirm().
    document.querySelectorAll('[data-delete-template]').forEach(function (btn) {
      btn.addEventListener('click', function (e) {
        e.preventDefault();
        e.stopImmediatePropagation();
        pendingTemplateId = btn.getAttribute('data-delete-template');
        pendingButton = btn;
        document.getElementById('tpl-confirm-dialog').hidden = false;
        document.getElementById('tpl-confirm-ok').focus();
      }, true);
    });
  };

  var TokenForm = {
    boardsAll: 'all',
    levelLabels: { read: 'Read', write: 'Write', full: 'Full', custom: 'Custom' },
    areaText: {
      boards: 'Boards, columns, swimlanes, palette, labels and fields.',
      columns: 'Create, rename, reorder and delete columns.',
      swimlanes: 'Create, rename, reorder and delete swimlanes.',
      colors: 'Create, edit, copy and delete palette colors.',
      fields: 'Create, edit and delete custom fields and their options.',
      templates: 'Save and delete board templates.',
      labels: 'Highlight, color and add labels.',
      epics: 'Close, reopen or turn an epic back into a task.',
      tasks: 'Create, edit, move, take or release the owner lease, bin and delete tasks.',
      subtasks: 'A card\'s outcomes.',
      outcomes: 'Edit the outcomes of a column that locks them.',
      links: 'Create and delete task links.',
      comments: 'Read and write comments, edit or delete anyone\'s.',
      attachments: 'Download, upload, rename and delete attachments.',
      time: 'Read, log, edit and delete time and run the timer.',
      settings: 'Read and change the account settings.',
      feeds: 'Manage a board\'s calendar feeds.',
      webhooks: 'Manage a board\'s webhooks.',
      inbound: 'Manage a board\'s inbound addresses.',
      tokens: 'Create child tokens.',
      roles: 'Create the standard roles and grant them on boards.',
    },
    areaName: function (group) {
      return group.charAt(0).toUpperCase() + group.slice(1);
    },
    areaDescription: function (area) {
      return TokenForm.areaText[area.name] || area.items.map(function (item) {
        return item.name.slice(area.name.length + 1).replace(/_/g, ' ');
      }).join(', ');
    },
    areas: function (catalog) {
      var order = [];
      var byName = {};
      catalog.forEach(function (item) {
        if (!byName[item.group]) {
          byName[item.group] = { name: item.group, items: [] };
          order.push(byName[item.group]);
        }
        byName[item.group].items.push(item);
      });
      return order;
    },
    tier: function (item) {
      return item.presets[0];
    },
    itemLevel: function (item) {
      var tier = TokenForm.tier(item);
      return tier === 'read' ? 'read' : tier === 'admin' ? 'full' : 'write';
    },
    levelPermissions: function (area, level) {
      var reach = { read: ['read'], write: ['read', 'work', 'lead'] }[level];
      return area.items
        .filter(function (item) { return !reach || reach.indexOf(TokenForm.tier(item)) >= 0; })
        .map(function (item) { return item.name; });
    },
    levels: function (area) {
      var kept = [];
      var last = 0;
      ['read', 'write', 'full'].forEach(function (level) {
        var size = TokenForm.levelPermissions(area, level).length;
        if (size > last) kept.push(level);
        last = Math.max(last, size);
      });
      return kept.concat('custom');
    },
    levelOf: function (area, held) {
      var inArea = area.items.filter(function (item) { return held.indexOf(item.name) >= 0; });
      var found = TokenForm.levels(area).filter(function (level) {
        var names = TokenForm.levelPermissions(area, level);
        return level !== 'custom' && names.length === inArea.length && names.every(function (name) {
          return held.indexOf(name) >= 0;
        });
      });
      return found.length ? found[0] : 'custom';
    },
    levelNote: function (area, level) {
      if (level === 'custom') return 'Tick each action yourself';
      var levels = TokenForm.levels(area);
      var before = levels[levels.indexOf(level) - 1];
      var known = before ? TokenForm.levelPermissions(area, before) : [];
      var names = TokenForm.levelPermissions(area, level)
        .filter(function (name) { return known.indexOf(name) < 0; })
        .map(function (name) { return name.slice(area.name.length + 1).replace(/_/g, ' '); });
      return (before ? 'Also ' : 'Includes ') + names.join(', ');
    },
    shown: function (areas, held) {
      return areas.filter(function (area) {
        return area.items.some(function (item) { return held.indexOf(item.name) >= 0; });
      }).map(function (area) { return area.name; });
    },
    required: function (catalog) {
      return catalog.filter(function (item) { return item.required; }).map(function (item) { return item.name; });
    },
    withRequired: function (catalog, held) {
      return held.concat(TokenForm.required(catalog).filter(function (name) { return held.indexOf(name) < 0; }));
    },
    standardNames: ['planner', 'implementer', 'reviewer', 'verifier', 'release', 'lead'],
    roleNote: function (role) {
      return role.description || role.permissions.length + ' permissions';
    },
    loadFailure: (what, ex) => 'Could not load ' + what + ': ' + ex.message + '.',
    showLoadFailure: (doc, box, what, ex, retry) => {
      const message = doc.createElement('p');
      message.className = 'settings-hint';
      message.textContent = TokenForm.loadFailure(what, ex);
      const button = doc.createElement('button');
      button.className = 'kf-btn kf-btn-link';
      button.type = 'button';
      button.textContent = 'Retry';
      button.addEventListener('click', retry);
      box.textContent = '';
      box.appendChild(message);
      box.appendChild(button);
    },
    loadRoles: function (load) {
      return load().then(
        function (roles) { return { roles: roles, error: '' }; },
        function (ex) { return { roles: [], error: 'Could not load roles: ' + ex.message }; }
      );
    },
    roleOrder: function (roles) {
      const names = TokenForm.standardNames;
      var standard = roles.filter(function (role) { return names.indexOf(role.name) >= 0; })
        .sort(function (a, b) { return names.indexOf(a.name) - names.indexOf(b.name); });
      var custom = roles.filter(function (role) { return names.indexOf(role.name) < 0; })
        .sort(function (a, b) { return a.name < b.name ? -1 : a.name > b.name ? 1 : 0; });
      return standard.concat(custom);
    },
    roleHeld: function (catalog, role) {
      return TokenForm.withRequired(catalog, role.permissions.filter(function (name) {
        return catalog.some(function (item) { return item.name === name; });
      }));
    },
    roleLeaves: function (catalog, requested, role) {
      const held = TokenForm.roleHeld(catalog, role);
      return catalog
        .filter((item) => requested.indexOf(item.name) >= 0 && held.indexOf(item.name) < 0)
        .map((item) => item.description);
    },
    matches: function (catalog, held, roles) {
      return roles.filter(function (role) {
        var wanted = TokenForm.roleHeld(catalog, role);
        return wanted.length === held.length && wanted.every(function (name) {
          return held.indexOf(name) >= 0;
        });
      });
    },
    sync: function (catalog, held, roles, roleName) {
      var found = TokenForm.matches(catalog, held, roles);
      var named = found.filter(function (role) { return role.name === roleName; });
      var names = found.map(function (role) { return role.name; });
      var pick = found.length === 1 ? found[0] : named.length === 1 ? named[0] : null;
      return {
        role: pick,
        hint: found.length > 1 && !pick
          ? 'These rows match the roles ' + names.slice(0, -1).join(', ') + ' and ' + names[names.length - 1] + '.'
          : '',
      };
    },
    body: function (catalog, form) {
      var request = {
        name: form.name,
        permissions: catalog
          .map(function (item) { return item.name; })
          .filter(function (name) { return form.ticked.indexOf(name) >= 0; }),
        boards: form.boards === null ? TokenForm.boardsAll : form.boards,
        expires_in_days: form.expiryDays,
      };
      if (form.roleId) request.role_id = form.roleId;
      if (form.childLifetimeHours) request.child_lifetime_hours = form.childLifetimeHours;
      if (form.issuesRoots) request.issues_roots = true;
      return request;
    },
    optIn: function (allTicked, optInTicked) {
      return Boolean(allTicked && optInTicked);
    },
    deviceCatalog: function (catalog, requested) {
      return catalog.filter(function (item) { return requested.indexOf(item.name) >= 0; });
    },
    deviceBoards: function (boards, ids, owners) {
      const known = owners || {};
      const named = boards.map((board) => (known[board.id]
        ? Object.assign({}, board, { name: board.name + ' (owned by ' + known[board.id] + ')' })
        : board));
      if (!ids) return named;
      const allowed = ids.split(',');
      return named.filter((board) => allowed.includes(board.id));
    },
    deviceRoles: function (catalog, roles, requested) {
      var needed = TokenForm.required(catalog);
      return roles.filter(function (role) {
        return role.permissions.concat(needed).every(function (name) { return requested.indexOf(name) >= 0; });
      });
    },
    deviceFields: function (catalog, form) {
      var fields = [['user_code', form.userCode], ['permissions_listed', '1']];
      catalog.forEach(function (item) {
        if (form.ticked.indexOf(item.name) >= 0) fields.push(['permissions', item.name]);
      });
      (form.boards || []).forEach(function (id) { fields.push(['boards', id]); });
      if (form.roleId) fields.push(['role_id', form.roleId]);
      fields.push(['expires_in_hours', form.expiryHours > 0 ? String(form.expiryHours) : 'never']);
      if (form.issuesRoots) fields.push(['issues_roots', 'on']);
      return fields;
    },
    deviceGrantFields: function (form) {
      var fields = [['user_code', form.userCode]];
      (form.boards || []).forEach(function (id) { fields.push(['boards', id]); });
      fields.push(['expires_in_hours', form.expiryHours > 0 ? String(form.expiryHours) : 'never']);
      if (form.issuesRoots) fields.push(['issues_roots', 'on']);
      return fields;
    },
    boardMatches: function (boards, term) {
      var needle = term.trim().toLowerCase();
      return boards.filter(function (board) { return board.name.toLowerCase().indexOf(needle) >= 0; });
    },
    boardChips: function (boards, picked) {
      return boards.filter(function (board) { return picked.indexOf(board.id) >= 0; });
    },
    boardToggle: function (picked, id) {
      return picked.indexOf(id) >= 0
        ? picked.filter(function (other) { return other !== id; })
        : picked.concat([id]);
    },
    reachingTokens: (tokenBoards, boardId) => tokenBoards.filter((boards) =>
      boards === TokenForm.boardsAll || boards.split(',').includes(boardId)).length,
    removeBoardMessage: (roleName, boardName, count) => {
      const head = `Remove "${boardName}" from "${roleName}"? `;
      if (count === 0) return `${head}No live token of this role reaches ${boardName}, so none will stop working.`;
      const one = count === 1;
      const reach = one ? `1 live token of this role reaches ${boardName}, and it` : `${count} live tokens of this role reach ${boardName}, and they`;
      return `${head}${reach} will stop working on every board, along with the tokens ${one ? 'it' : 'they'} issued. Issue ${one ? 'a new one' : 'new ones'} afterwards.`;
    },
    expiryChoices: function (now) {
      return [[0, 'Never'], [30, '30 days'], [90, '90 days'], [365, '1 year']].map(function (entry) {
        return {
          value: entry[0],
          label: entry[1],
          ends: entry[0] === 0
            ? 'No end date'
            : 'Ends ' + new Date(now + entry[0] * 86400000).toISOString().slice(0, 10) + ' UTC',
        };
      });
    },
    deviceHoursLabel: (hours, maxHours) => {
      if (hours === maxHours) return '1 year';
      if (hours % 24 === 0) return hours / 24 + (hours === 24 ? ' day' : ' days');
      return hours + (hours === 1 ? ' hour' : ' hours');
    },
    deviceExpiryChoices: (requestedHours, defaultHours, maxHours) => {
      return (now) => {
        const named = requestedHours > 0;
        const limit = named ? requestedHours : maxHours;
        const steps = Array.from(new Set([1, 8, 24, 720, defaultHours, maxHours]));
        const hours = steps.filter((value) => value <= limit);
        if (hours.indexOf(limit) < 0) hours.push(limit);
        hours.sort((a, b) => a - b);
        const choices = hours.map((value) => {
          return {
            value: value,
            label: TokenForm.deviceHoursLabel(value, maxHours),
            ends: 'Ends ' + new Date(now + value * 3600000).toISOString().slice(0, 10) + ' UTC',
          };
        });
        if (!named) choices.push({ value: 0, label: 'Never', ends: 'No end date' });
        return choices;
      };
    },
    expiryDefault: 365,
    lifetimeDefaultHours: 1,
    lifetimeMaxHours: 8,
    lifetimeChoices: () => Array.from({ length: TokenForm.lifetimeMaxHours }, (_, index) => index + 1).map((hours) => ({
      value: hours,
      label: hours + (hours === 1 ? ' hour' : ' hours'),
      ends: hours === TokenForm.lifetimeDefaultHours ? 'Default' : '',
    })),
    lifetimeField: { label: 'Child token lifetime', key: 'lifetime' },
  };

  var pickerMenu = null;

  function closePickerMenu() {
    if (!pickerMenu) return;
    pickerMenu.node.remove();
    pickerMenu.anchor.setAttribute('aria-expanded', 'false');
    pickerMenu = null;
  }

  function openPickerMenu(anchor, node) {
    closePickerMenu();
    document.body.appendChild(node);
    var rect = anchor.getBoundingClientRect();
    var room = window.innerHeight - rect.bottom - 12;
    var above = room < node.offsetHeight && rect.top > room;
    node.style.left = Math.max(8, Math.min(rect.left, window.innerWidth - node.offsetWidth - 8)) + 'px';
    if (above) {
      node.style.bottom = (window.innerHeight - rect.top + 4) + 'px';
      node.style.maxHeight = (rect.top - 16) + 'px';
    } else {
      node.style.top = (rect.bottom + 4) + 'px';
      node.style.maxHeight = room + 'px';
    }
    anchor.setAttribute('aria-expanded', 'true');
    pickerMenu = { node: node, anchor: anchor };
  }

  document.addEventListener('mousedown', function (event) {
    if (pickerMenu && !pickerMenu.node.contains(event.target) && !pickerMenu.anchor.contains(event.target)) {
      closePickerMenu();
    }
  });
  document.addEventListener('focusin', function (event) {
    if (pickerMenu && !pickerMenu.node.contains(event.target) && !pickerMenu.anchor.contains(event.target)) {
      closePickerMenu();
    }
  });
  const pickerMenuItems = (node) => Array.from(node.querySelectorAll('button:not([disabled]), input:not([disabled])'));

  document.addEventListener('keydown', function (event) {
    if (!pickerMenu) return;
    if (event.key === 'Escape') {
      event.stopPropagation();
      const anchor = pickerMenu.anchor;
      closePickerMenu();
      anchor.focus();
      return;
    }
    if (event.key !== 'Tab') return;
    const items = pickerMenuItems(pickerMenu.node);
    if (!items.length) return;
    if (event.target === pickerMenu.anchor) {
      event.preventDefault();
      (event.shiftKey ? items[items.length - 1] : items[0]).focus();
    } else if (event.shiftKey && event.target === items[0]) {
      event.preventDefault();
      pickerMenu.anchor.focus();
    } else if (!event.shiftKey && event.target === items[items.length - 1]) {
      event.preventDefault();
      const anchor = pickerMenu.anchor;
      closePickerMenu();
      anchor.focus();
    }
  }, true);
  window.addEventListener('resize', closePickerMenu);

  function pickerEl(tag, className, text) {
    var node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function pickerChevron(up) {
    var svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('width', '12');
    svg.setAttribute('height', '12');
    svg.setAttribute('viewBox', '0 0 12 12');
    svg.setAttribute('aria-hidden', 'true');
    svg.setAttribute('focusable', 'false');
    var path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
    path.setAttribute('d', up ? 'M2 8l4-4 4 4' : 'M2 4l4 4 4-4');
    path.setAttribute('fill', 'none');
    path.setAttribute('stroke', 'currentColor');
    path.setAttribute('stroke-width', '1.6');
    svg.appendChild(path);
    return svg;
  }

  function pickerSelect(id, key, name, note, fillMenu) {
    const button = pickerEl('button', 'pk-select');
    button.type = 'button';
    button.id = id;
    button.dataset.pickKey = key;
    button.setAttribute('aria-haspopup', 'menu');
    button.setAttribute('aria-expanded', 'false');
    button.appendChild(pickerEl('span', 'pk-select-name', name));
    if (note !== null) button.appendChild(pickerEl('span', 'pk-select-note', note));
    button.appendChild(pickerChevron(false));
    button.addEventListener('click', () => {
      if (pickerMenu && pickerMenu.anchor === button) { closePickerMenu(); return; }
      const menu = pickerEl('div', 'pk-menu pk-menu-roles');
      menu.setAttribute('role', 'menu');
      fillMenu(menu);
      openPickerMenu(button, menu);
    });
    return button;
  }

  function pickerTrigger(key) {
    if (!key) return null;
    var triggers = document.querySelectorAll('[data-pick-key]');
    for (var i = 0; i < triggers.length; i++) {
      if (triggers[i].dataset.pickKey === key) return triggers[i];
    }
    return null;
  }

  function focusPickerTrigger(key) {
    var trigger = pickerTrigger(key);
    if (trigger) trigger.focus();
  }

  function anchorPickerMenu(key) {
    var trigger = pickerTrigger(key);
    if (!trigger || !pickerMenu) return;
    pickerMenu.anchor = trigger;
    trigger.setAttribute('aria-expanded', 'true');
  }

  function pickerOption(name, note, active, onPick) {
    var button = pickerEl('button', 'pk-opt' + (active ? ' pk-opt-on' : ''));
    button.type = 'button';
    button.setAttribute('role', 'menuitemradio');
    button.setAttribute('aria-checked', active ? 'true' : 'false');
    button.appendChild(pickerEl('span', 'pk-opt-tick', active ? '✓' : ''));
    var text = pickerEl('span', 'pk-opt-text');
    text.appendChild(pickerEl('span', 'pk-opt-name', name));
    text.appendChild(pickerEl('span', 'pk-opt-note', note));
    button.appendChild(text);
    button.addEventListener('click', function () {
      var key = pickerMenu ? pickerMenu.anchor.dataset.pickKey : '';
      closePickerMenu();
      onPick();
      focusPickerTrigger(key);
    });
    return button;
  }

  function mountBoardPicker(root) {
    var boards = [];
    var picked = [];
    var only = false;
    var chips = pickerEl('div', 'pk-chips');

    function renderChips() {
      chips.textContent = '';
      TokenForm.boardChips(boards, picked).forEach(function (board) {
        var chip = pickerEl('span', 'pk-chip');
        chip.appendChild(pickerEl('span', 'pk-chip-name', board.name));
        var remove = pickerEl('button', 'pk-chip-remove', '×');
        remove.type = 'button';
        remove.setAttribute('aria-label', 'Remove ' + board.name);
        remove.addEventListener('click', function () {
          picked = TokenForm.boardToggle(picked, board.id);
          renderChips();
        });
        chip.appendChild(remove);
        chips.appendChild(chip);
      });
    }

    function accessButton() {
      return pickerSelect(root.id + '-access', 'access', only ? 'Only select boards' : 'All boards', null, (menu) => {
        menu.appendChild(pickerOption('All boards', 'Every board of the account, including new ones.', !only, function () {
          only = false;
          render();
        }));
        menu.appendChild(pickerOption('Only select boards', 'Just the boards you pick.', only, function () {
          only = true;
          render();
        }));
      });
    }

    function selectButton() {
      var button = pickerEl('button', 'pk-add', 'Select boards');
      button.type = 'button';
      button.dataset.pickKey = 'select';
      button.setAttribute('aria-haspopup', 'menu');
      button.setAttribute('aria-expanded', 'false');
      button.addEventListener('click', function () {
        if (pickerMenu && pickerMenu.anchor === button) { closePickerMenu(); return; }
        var menu = pickerEl('div', 'pk-menu pk-menu-add');
        var top = pickerEl('div', 'pk-menu-top');
        top.appendChild(pickerEl('span', 'pk-menu-heading', 'Select boards'));
        var close = pickerEl('button', 'pk-remove', '×');
        close.type = 'button';
        close.setAttribute('aria-label', 'Close');
        close.addEventListener('click', function () {
          var key = pickerMenu ? pickerMenu.anchor.dataset.pickKey : '';
          closePickerMenu();
          focusPickerTrigger(key);
        });
        top.appendChild(close);
        menu.appendChild(top);
        var search = pickerEl('label', 'pk-search');
        var input = document.createElement('input');
        input.type = 'text';
        input.placeholder = 'Search boards';
        input.setAttribute('aria-label', 'Search boards');
        search.appendChild(input);
        menu.appendChild(search);
        var list = pickerEl('div', 'pk-menu-list');
        var empty = pickerEl('p', 'pk-menu-empty', 'No board matches.');
        menu.appendChild(list);
        menu.appendChild(empty);
        function filter() {
          var found = TokenForm.boardMatches(boards, input.value);
          list.textContent = '';
          found.forEach(function (board) {
            var label = pickerEl('label', 'pk-menu-check');
            var box = document.createElement('input');
            box.type = 'checkbox';
            box.checked = picked.indexOf(board.id) >= 0;
            box.addEventListener('change', function () {
              picked = TokenForm.boardToggle(picked, board.id);
              renderChips();
            });
            label.appendChild(box);
            label.appendChild(document.createTextNode(' ' + board.name));
            list.appendChild(label);
          });
          empty.hidden = found.length > 0;
        }
        input.addEventListener('input', filter);
        filter();
        openPickerMenu(button, menu);
        input.focus();
      });
      return button;
    }

    function render() {
      root.textContent = '';
      var field = pickerEl('div', 'pk-field');
      var label = pickerEl('label', 'pk-label', 'Board access');
      label.htmlFor = root.id + '-access';
      field.appendChild(label);
      field.appendChild(accessButton());
      if (only) {
        field.appendChild(selectButton());
        renderChips();
        field.appendChild(chips);
      }
      root.appendChild(field);
    }

    render();
    return {
      setBoards: function (found) { boards = found; renderChips(); },
      value: function () {
        return only ? TokenForm.boardChips(boards, picked).map(function (board) { return board.id; }) : null;
      },
      reset: function () { only = false; picked = []; render(); },
    };
  }

  function mountChoiceMenu(root, first, choicesOf, field) {
    var start = first === undefined ? TokenForm.expiryDefault : first;
    choicesOf = choicesOf || TokenForm.expiryChoices;
    field = field || { label: 'Expires', key: 'expiry' };
    var value = start;

    function render() {
      root.textContent = '';
      var wrap = pickerEl('div', 'pk-field');
      var label = pickerEl('label', 'pk-label', field.label);
      label.htmlFor = root.id + '-choice';
      wrap.appendChild(label);
      var choices = choicesOf(Date.now());
      var current = choices.filter(function (choice) { return choice.value === value; })[0];
      wrap.appendChild(pickerSelect(root.id + '-choice', field.key, current.label, current.ends, (menu) => {
        choicesOf(Date.now()).forEach(function (choice) {
          menu.appendChild(pickerOption(choice.label, choice.ends, choice.value === value, function () {
            value = choice.value;
            render();
          }));
        });
      }));
      root.appendChild(wrap);
    }

    render();
    return {
      value: function () { return value; },
      reset: function () { value = start; render(); },
    };
  }

  function confirmThen(title, message, label, action) {
    document.getElementById('confirm-title').textContent = title;
    document.getElementById('confirm-message').textContent = message;
    var okBtn = document.getElementById('confirm-ok');
    var fresh = okBtn.cloneNode(true);
    fresh.textContent = label;
    okBtn.parentNode.replaceChild(fresh, okBtn);
    fresh.addEventListener('click', function () {
      document.getElementById('confirm-dialog').hidden = true;
      action();
    });
    document.getElementById('confirm-dialog').hidden = false;
    fresh.focus();
  }

  function loadJson(url) {
    return fetch(url, { headers: { 'Accept': 'application/json' } }).then(function (r) {
      if (!r.ok) throw new Error('HTTP ' + r.status);
      return r.json();
    });
  }

  function mountPermissionPicker(root, catalog, roles, options) {
    const showActAs = !options || options.actAs !== false;
    const requested = options && options.requested;
    var areas = TokenForm.areas(catalog);
    var held = [];
    var listed = [];
    var open = [];
    var role = null;
    var hint = '';
    var locked = false;
    var preferred = null;

    function areaNamed(name) {
      return areas.filter(function (area) { return area.name === name; })[0];
    }

    function inArea(area) {
      return area.items.map(function (item) { return item.name; }).filter(function (name) {
        return held.indexOf(name) >= 0;
      });
    }

    function setArea(area, names) {
      var inside = area.items.map(function (item) { return item.name; });
      held = held.filter(function (name) { return inside.indexOf(name) < 0; }).concat(names);
    }

    function changed() {
      held = TokenForm.withRequired(catalog, held);
      TokenForm.shown(areas, TokenForm.required(catalog)).forEach(function (name) {
        if (listed.indexOf(name) < 0) listed.push(name);
      });
      var synced = TokenForm.sync(catalog, held, roles, preferred);
      role = synced.role;
      hint = synced.hint;
      locked = false;
      render();
    }

    function actAsButton() {
      return pickerSelect(root.id + '-role', 'role', role ? role.name : 'Custom', role ? 'role' : 'no role', (menu) => {
        if (roles.length) menu.appendChild(pickerEl('span', 'pk-menu-title', 'ROLES'));
        TokenForm.roleOrder(roles).forEach(function (candidate) {
          menu.appendChild(pickerOption(candidate.name, TokenForm.roleNote(candidate),
            role !== null && role.id === candidate.id, function () {
              role = candidate;
              preferred = candidate.name;
              hint = '';
              held = TokenForm.roleHeld(catalog, candidate);
              listed = TokenForm.shown(areas, held);
              open = [];
              locked = true;
              render();
            }));
        });
        if (roles.length) menu.appendChild(pickerEl('div', 'pk-menu-rule'));
        menu.appendChild(pickerOption('Custom', 'No role. Pick each area yourself.', role === null, function () {
          role = null;
          preferred = null;
          hint = '';
          locked = false;
          render();
        }));
      });
    }

    function levelButton(area, level) {
      var button = pickerEl('button', 'pk-access');
      button.type = 'button';
      button.dataset.pickKey = 'level-' + area.name;
      button.setAttribute('aria-haspopup', 'menu');
      button.setAttribute('aria-expanded', 'false');
      button.appendChild(pickerEl('span', 'pk-access-label', 'Access:'));
      button.appendChild(pickerEl('strong', '', TokenForm.levelLabels[level]));
      button.appendChild(pickerChevron(open.indexOf(area.name) >= 0));
      button.addEventListener('click', function () {
        if (pickerMenu && pickerMenu.anchor === button) { closePickerMenu(); return; }
        var menu = pickerEl('div', 'pk-menu pk-menu-levels');
        menu.setAttribute('role', 'menu');
        menu.appendChild(pickerEl('span', 'pk-menu-title', 'ACCESS: ' + TokenForm.areaName(area.name).toUpperCase()));
        TokenForm.levels(area).forEach(function (choice) {
          menu.appendChild(pickerOption(TokenForm.levelLabels[choice], TokenForm.levelNote(area, choice),
            choice === level, function () {
              if (choice === 'custom') {
                if (open.indexOf(area.name) < 0) open.push(area.name);
              } else {
                open = open.filter(function (name) { return name !== area.name; });
                setArea(area, TokenForm.levelPermissions(area, choice));
              }
              changed();
            }));
        });
        openPickerMenu(button, menu);
      });
      return button;
    }

    function customPanel(area) {
      var panel = pickerEl('div', 'pk-custom');
      area.items.forEach(function (item) {
        var label = pickerEl('label', 'pk-check');
        var input = document.createElement('input');
        input.type = 'checkbox';
        input.value = item.name;
        input.checked = held.indexOf(item.name) >= 0;
        input.disabled = item.required === true;
        input.addEventListener('change', function () {
          var next = inArea(area).filter(function (name) { return name !== item.name; });
          if (input.checked) next.push(item.name);
          setArea(area, next);
          changed();
        });
        label.appendChild(input);
        var text = pickerEl('span', '', item.description + ' ');
        text.appendChild(pickerEl('span', 'pk-check-level', TokenForm.levelLabels[TokenForm.itemLevel(item)]));
        label.appendChild(text);
        panel.appendChild(label);
      });
      return panel;
    }

    function rowFor(area) {
      var level = open.indexOf(area.name) >= 0 ? 'custom' : TokenForm.levelOf(area, held);
      var row = pickerEl('div', 'pk-row');
      row.dataset.area = area.name;
      var head = pickerEl('div', 'pk-row-head');
      var info = pickerEl('div', 'pk-row-info');
      var title = pickerEl('span', 'pk-row-name', TokenForm.areaName(area.name));
      var required = area.items.some(function (item) { return item.required; });
      if (required) title.appendChild(pickerEl('span', 'pk-required', 'Required'));
      info.appendChild(title);
      info.appendChild(pickerEl('span', 'pk-row-text', TokenForm.areaDescription(area)));
      head.appendChild(info);
      if (locked) {
        var pill = pickerEl('button', 'pk-pill', TokenForm.levelLabels[TokenForm.levelOf(area, held)]);
        pill.type = 'button';
        pill.addEventListener('click', function () {
          role = null;
          locked = false;
          render();
        });
        head.appendChild(pill);
      } else {
        head.appendChild(levelButton(area, level));
        if (required) {
          head.appendChild(pickerEl('span', 'pk-gap'));
        } else {
          var remove = pickerEl('button', 'pk-remove', '×');
          remove.type = 'button';
          remove.setAttribute('aria-label', 'Remove ' + TokenForm.areaName(area.name));
          remove.addEventListener('click', function () {
            setArea(area, []);
            listed = listed.filter(function (name) { return name !== area.name; });
            open = open.filter(function (name) { return name !== area.name; });
            changed();
          });
          head.appendChild(remove);
        }
      }
      row.appendChild(head);
      if (!locked && open.indexOf(area.name) >= 0) {
        row.classList.add('pk-row-open');
        row.appendChild(customPanel(area));
      }
      return row;
    }

    function addButton() {
      var button = pickerEl('button', 'pk-add');
      button.type = 'button';
      button.dataset.pickKey = 'add';
      button.setAttribute('aria-haspopup', 'menu');
      button.setAttribute('aria-expanded', 'false');
      var plus = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
      plus.setAttribute('width', '12');
      plus.setAttribute('height', '12');
      plus.setAttribute('viewBox', '0 0 12 12');
      plus.setAttribute('aria-hidden', 'true');
      plus.setAttribute('focusable', 'false');
      var path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
      path.setAttribute('d', 'M6 1v10M1 6h10');
      path.setAttribute('stroke', 'currentColor');
      path.setAttribute('stroke-width', '1.6');
      plus.appendChild(path);
      button.appendChild(plus);
      button.appendChild(document.createTextNode(' Add permissions'));
      button.addEventListener('click', function () {
        if (pickerMenu && pickerMenu.anchor === button) { closePickerMenu(); return; }
        var offered = areas.filter(function (area) { return listed.indexOf(area.name) < 0; });
        var menu = pickerEl('div', 'pk-menu pk-menu-add');
        var top = pickerEl('div', 'pk-menu-top');
        top.appendChild(pickerEl('span', 'pk-menu-heading', 'Add permissions'));
        var close = pickerEl('button', 'pk-remove', '×');
        close.type = 'button';
        close.setAttribute('aria-label', 'Close');
        close.addEventListener('click', function () {
          var key = pickerMenu ? pickerMenu.anchor.dataset.pickKey : '';
          closePickerMenu();
          focusPickerTrigger(key);
        });
        top.appendChild(close);
        menu.appendChild(top);
        var search = pickerEl('label', 'pk-search');
        var input = document.createElement('input');
        input.type = 'text';
        input.placeholder = 'Search areas';
        input.setAttribute('aria-label', 'Search areas');
        search.appendChild(input);
        menu.appendChild(search);
        var list = pickerEl('div', 'pk-menu-list');
        var empty = pickerEl('p', 'pk-menu-empty', 'No area left to add.');
        offered.forEach(function (area) {
          var label = pickerEl('label', 'pk-menu-check');
          label.dataset.area = area.name;
          var box = document.createElement('input');
          box.type = 'checkbox';
          box.addEventListener('change', function () {
            if (box.checked) {
              listed.push(area.name);
              var read = TokenForm.levels(area)[0];
              if (!inArea(area).length && read !== 'custom') setArea(area, TokenForm.levelPermissions(area, read));
            } else {
              listed = listed.filter(function (name) { return name !== area.name; });
              setArea(area, []);
            }
            changed();
            anchorPickerMenu('add');
          });
          label.appendChild(box);
          label.appendChild(document.createTextNode(' ' + TokenForm.areaName(area.name)));
          list.appendChild(label);
        });
        menu.appendChild(list);
        menu.appendChild(empty);
        function filter() {
          var term = input.value.trim().toLowerCase();
          var count = 0;
          list.querySelectorAll('label').forEach(function (label) {
            var match = label.dataset.area.indexOf(term) >= 0;
            label.hidden = !match;
            if (match) count++;
          });
          empty.hidden = count > 0;
        }
        input.addEventListener('input', filter);
        filter();
        openPickerMenu(button, menu);
        input.focus();
      });
      return button;
    }

    function render() {
      root.textContent = '';
      if (showActAs) {
        const act = pickerEl('div', 'pk-field');
        const actLabel = pickerEl('label', 'pk-label', 'Act as');
        actLabel.htmlFor = root.id + '-role';
        act.appendChild(actLabel);
        act.appendChild(actAsButton());
        if (role) {
          act.appendChild(pickerEl('p', 'pk-hint', 'The token acts as this role, and its comments, moves and time show the role’s name.'));
          const leaves = requested ? TokenForm.roleLeaves(catalog, requested, role) : [];
          if (leaves.length) {
            const items = leaves.map((text) => text.replace(/\.$/, ''));
            act.appendChild(pickerEl('p', 'pk-hint', 'Role ' + role.name + ' leaves out: ' + items.join(', ') + '.'));
          }
        } else if (hint) act.appendChild(pickerEl('p', 'pk-hint', hint));
        root.appendChild(act);
      }

      var perms = pickerEl('div', 'pk-field');
      var heading = pickerEl('div', 'pk-heading');
      heading.appendChild(pickerEl('span', 'pk-label', 'Permissions'));
      if (locked) heading.appendChild(pickerEl('span', 'pk-hint', 'From the role. Change any row to switch to Custom.'));
      perms.appendChild(heading);
      var box = pickerEl('div', 'pk-box');
      if (!locked) {
        var bar = pickerEl('div', 'pk-bar');
        bar.appendChild(pickerEl('span', 'pk-count', listed.length + (listed.length === 1 ? ' area' : ' areas')));
        bar.appendChild(addButton());
        box.appendChild(bar);
      }
      var rows = pickerEl('div', 'pk-rows');
      areas.filter(function (area) { return listed.indexOf(area.name) >= 0; }).forEach(function (area) {
        rows.appendChild(rowFor(area));
      });
      box.appendChild(rows);
      perms.appendChild(box);
      root.appendChild(perms);
    }

    function start(names, roleName) {
      preferred = roleName || null;
      held = TokenForm.withRequired(catalog, names.filter(function (name) {
        return catalog.some(function (item) { return item.name === name; });
      }));
      listed = TokenForm.shown(areas, held);
      open = [];
      var synced = TokenForm.sync(catalog, held, roles, roleName);
      role = synced.role;
      hint = synced.hint;
      locked = false;
      render();
    }

    return {
      held: function () { return held.slice(); },
      roleId: function () { return role ? role.id : null; },
      start: start,
      reset: function () {
        start([]);
      },
    };
  }

  const TabKeys = {
    step: (names, current, key) => {
      const at = names.indexOf(current);
      const to = key === 'ArrowRight' ? at + 1 : key === 'ArrowLeft' ? at - 1 :
        key === 'Home' ? 0 : key === 'End' ? names.length - 1 : null;
      return to === null ? null : names[(to + names.length) % names.length];
    },
  };

  var TokenTabs = {
    names: ['create', 'debug', 'list'],
    pane: 'api-tokens',
    fromHash: function (hash) {
      var parts = hash.replace(/^#/, '').split('/');
      return parts[0] === TokenTabs.pane && TokenTabs.names.indexOf(parts[1]) >= 0 ? parts[1] : TokenTabs.names[0];
    },
    toHash: function (name) {
      return '#' + TokenTabs.pane + (name === TokenTabs.names[0] ? '' : '/' + name);
    },
    paneOf: function (hash) {
      return hash.replace(/^#/, '').split('/')[0];
    },
    step: function (current, key) {
      return TabKeys.step(TokenTabs.names, current, key);
    },
  };

  const RoleTabs = {
    step: (ids, current, key) => TabKeys.step(ids, current, key),
    show: (tabs, cards, id) => {
      tabs.forEach((tab) => {
        const on = tab.dataset.roleTab === id;
        tab.setAttribute('aria-selected', on ? 'true' : 'false');
        tab.tabIndex = on ? 0 : -1;
      });
      cards.forEach((card) => { card.hidden = card.dataset.roleId !== id; });
    },
  };

  const NewRoleMemo = {
    key: 'pomb-new-role',
    take: () => {
      try {
        const id = sessionStorage.getItem(NewRoleMemo.key);
        sessionStorage.removeItem(NewRoleMemo.key);
        return id || null;
      } catch (e) {
        return null;
      }
    },
    keep: (id) => {
      try {
        sessionStorage.setItem(NewRoleMemo.key, id);
      } catch (e) {}
    },
  };

  const PaneTabs = {
    owner: (field) => {
      const panel = field.closest('[data-pane-panel]');
      return panel ? panel.dataset.panePanel : null;
    },
    show: (tabs, panels, id) => {
      tabs.forEach((tab) => {
        const on = tab.dataset.paneTab === id;
        tab.setAttribute('aria-selected', on ? 'true' : 'false');
        tab.tabIndex = on ? 0 : -1;
      });
      panels.forEach((panel) => { panel.hidden = panel.dataset.panePanel !== id; });
    },
  };

  const PaneHash = {
    sub: (hash, pane, ids) => {
      const parts = hash.replace(/^#/, '').split('/');
      return parts.length === 2 && parts[0] === pane && ids.includes(parts[1]) ? parts[1] : null;
    },
  };

  const RoleForm = {
    body: (name, catalog, held, all) => {
      const body = { name: name.trim() };
      const listed = catalog.map((item) => item.name).filter((permission) => held.includes(permission));
      if (listed.length || !all) body.permissions = listed;
      if (typeof all === 'boolean') body.all = all;
      return body;
    },
    withMissing: (stored, missing) => Array.from(new Set(stored.concat(missing).filter((name) => name !== ''))),
  };

  var TokenSort = {
    columns: ['name', 'token', 'scope', 'created', 'last_used', 'last_client', 'expires'],
    numeric: ['created', 'last_used', 'expires'],
    toggle: function (state, column) {
      return { column: column, direction: state && state.column === column && state.direction === 'ascending' ? 'descending' : 'ascending' };
    },
    compare: function (column, a, b) {
      var numeric = TokenSort.numeric.indexOf(column) >= 0;
      if (numeric) {
        if (a === '' || b === '') return a === b ? 0 : a === '' ? 1 : -1;
        return Number(a) - Number(b);
      }
      var x = a.toLowerCase();
      var y = b.toLowerCase();
      return x < y ? -1 : x > y ? 1 : 0;
    },
    order: function (rows, column, direction) {
      var sign = direction === 'descending' ? -1 : 1;
      var numeric = TokenSort.numeric.indexOf(column) >= 0;
      return rows.map(function (row, index) { return { row: row, index: index }; }).sort(function (a, b) {
        var x = a.row[column];
        var y = b.row[column];
        if (numeric && (x === '' || y === '')) return TokenSort.compare(column, x, y) || a.index - b.index;
        return sign * TokenSort.compare(column, x, y) || a.index - b.index;
      }).map(function (entry) { return entry.row; });
    },
    group: (rows, column, direction) => {
      const ids = new Set(rows.map((row) => row.id));
      const kids = new Map();
      rows.forEach((row) => {
        if (!row.parent || !ids.has(row.parent)) return;
        if (!kids.has(row.parent)) kids.set(row.parent, []);
        kids.get(row.parent).push(row);
      });
      const roots = rows.filter((row) => !row.parent || !ids.has(row.parent));
      const out = [];
      const place = (row) => {
        out.push(row);
        TokenSort.order(kids.get(row.id) || [], column, direction).forEach(place);
      };
      TokenSort.order(roots, column, direction).forEach(place);
      return out;
    },
  };

  const TokenInspect = {
    lastClient: (data) => {
      const parts = [data.last_used_network, data.last_used_agent].filter(Boolean);
      if (parts.length) return parts.join(' - ');
      return data.last_used_at ? 'unknown' : 'never';
    },
    fill: (doc, data) => {
      doc.getElementById('token-inspect-name').textContent = data.name;
      doc.getElementById('token-inspect-expiry').textContent = data.expires_at
        ? 'expires ' + new Date(data.expires_at * 1000).toISOString().slice(0, 10)
        : 'never expires';
      doc.getElementById('token-inspect-last-client').textContent = 'Last client: ' + TokenInspect.lastClient(data);
      doc.getElementById('token-inspect-boards').textContent = data.boards === TokenForm.boardsAll
        ? 'Boards: all'
        : 'Boards: ' + data.boards.map((board) => board.name).join(', ');
      const list = doc.getElementById('token-inspect-permissions');
      list.textContent = '';
      data.permissions.forEach((name) => {
        const item = doc.createElement('li');
        item.textContent = name;
        list.appendChild(item);
      });
    },
  };

  const WIZARD_STEP = Object.freeze({ TYPE: 'type', NAME: 'name', LAYOUT: 'layout', COLUMNS: 'columns' });
  const WIZARD_TYPE = Object.freeze({ BOARD: 'board', DASHBOARD: 'dashboard' });

  function wizardSteps(type) {
    if (type === WIZARD_TYPE.DASHBOARD) return [WIZARD_STEP.TYPE, WIZARD_STEP.NAME];
    return [WIZARD_STEP.TYPE, WIZARD_STEP.NAME, WIZARD_STEP.LAYOUT, WIZARD_STEP.COLUMNS];
  }

  function wizardNext(steps, current) {
    return steps[Math.min(steps.indexOf(current) + 1, steps.length - 1)];
  }

  function wizardBack(steps, current) {
    return steps[Math.max(steps.indexOf(current) - 1, 0)];
  }

  function wireCreateWizard({ makingDashboard, copyRadio, copyName, showError }) {
    let current = WIZARD_STEP.TYPE;
    const panels = document.querySelectorAll('[data-nb-step]');
    const marks = document.querySelectorAll('[data-nb-indicator]');
    const back = document.getElementById('nb-back');
    const next = document.getElementById('nb-next');
    const create = document.getElementById('nb-create');
    const flow = () => wizardSteps(makingDashboard() ? WIZARD_TYPE.DASHBOARD : WIZARD_TYPE.BOARD);
    const copying = () => !!copyRadio && copyRadio.checked;
    const showColumns = () => {
      const box = document.getElementById('nb-columns');
      box.textContent = '';
      const picked = document.querySelector('input[name="template_id"]:checked');
      const card = picked && picked.closest('.nb-card');
      const preview = card && card.querySelector('.nb-preview');
      if (copying()) {
        box.textContent = 'The copy keeps the columns of the board you picked.';
      } else if (preview) {
        box.appendChild(preview.cloneNode(true));
      } else {
        box.textContent = 'This layout starts with no columns.';
      }
    };
    const show = () => {
      const steps = flow();
      if (steps.indexOf(current) < 0) current = steps[0];
      Array.prototype.forEach.call(panels, (panel) => {
        panel.hidden = panel.getAttribute('data-nb-step') !== current;
      });
      Array.prototype.forEach.call(marks, (mark) => {
        const step = mark.getAttribute('data-nb-indicator');
        mark.hidden = steps.indexOf(step) < 0;
        mark.classList.toggle('nb-step-on', step === current);
      });
      const last = current === steps[steps.length - 1];
      back.hidden = current === steps[0];
      next.hidden = last;
      create.hidden = !last;
      if (current === WIZARD_STEP.NAME) document.getElementById('nb-name').focus();
      if (current === WIZARD_STEP.COLUMNS) showColumns();
    };
    const refusal = () => {
      const label = makingDashboard() ? 'Dashboard' : 'Board';
      if (current === WIZARD_STEP.NAME) {
        const name = document.getElementById('nb-name').value.trim();
        if (!name) return `${label} name is required.`;
        if (Array.from(name).length > NAME_MAX_CHARS) return `${label} name must be 1-100 characters.`;
      }
      if (current === WIZARD_STEP.LAYOUT && copying()) {
        const name = copyName.value.trim();
        if (!name) return 'Name of copy is required.';
        if (Array.from(name).length > NAME_MAX_CHARS) return 'Board name must be 1-100 characters.';
      }
      return '';
    };
    next.addEventListener('click', () => {
      const problem = refusal();
      if (problem) { showError(problem); return; }
      document.getElementById('nb-error').hidden = true;
      current = wizardNext(flow(), current);
      show();
    });
    back.addEventListener('click', () => {
      document.getElementById('nb-error').hidden = true;
      current = wizardBack(flow(), current);
      show();
    });
    return { show, advance: () => (next.hidden ? create : next).click() };
  }

  function presentIds(ids) {
    return ids.filter((id) => document.getElementById(id));
  }

  function swapFromPage(url, ids, rebind) {
    const carried = (name) => name === 'style' || name.startsWith('data-');
    return fetch(url, { headers: { 'Accept': 'text/html' } })
      .then((r) => {
        if (!r.ok) throw new Error('HTTP ' + r.status);
        return r.text();
      })
      .then((html) => {
        const doc = new DOMParser().parseFromString(html, 'text/html');
        const pairs = ids.map((id) => {
          const fresh = doc.getElementById(id);
          const current = document.getElementById(id);
          if (!fresh || !current) throw new Error('the page has no #' + id);
          return { id, fresh, current };
        });
        pairs.forEach(({ id, fresh, current }) => {
          const held = current.contains(document.activeElement);
          current.innerHTML = fresh.innerHTML;
          Array.from(current.attributes).forEach((attr) => {
            if (carried(attr.name) && !fresh.hasAttribute(attr.name)) current.removeAttribute(attr.name);
          });
          Array.from(fresh.attributes).forEach((attr) => {
            if (carried(attr.name)) current.setAttribute(attr.name, attr.value);
          });
          if (held) {
            if (!current.hasAttribute('tabindex')) current.setAttribute('tabindex', '-1');
            current.focus();
          }
          rebind(current, id);
        });
      });
  }

  let permissionCatalog = null;
  function wireAgentRoles(pane, deps) {
    const { jsonRequest, failed, refresh } = deps;
    const rolesError = document.getElementById('roles-error');
    const rolePickers = {};
    const roleTabs = Array.from(pane.querySelectorAll('[data-role-tab]'));
    const roleCards = Array.from(pane.querySelectorAll('.role-card, .role-new-card'));
    const roleIds = roleTabs.map((tab) => tab.dataset.roleTab);
    const freshCard = pane.querySelector('.role-new-card');
    const madeRole = NewRoleMemo.take();
    if (madeRole && roleIds.includes(madeRole)) RoleTabs.show(roleTabs, roleCards, madeRole);
    roleTabs.forEach((tab) => {
      tab.addEventListener('click', () => RoleTabs.show(roleTabs, roleCards, tab.dataset.roleTab));
      tab.addEventListener('keydown', (e) => {
        if (e.metaKey || e.ctrlKey || e.altKey) return;
        const next = RoleTabs.step(roleIds, tab.dataset.roleTab, e.key);
        if (next === null) return;
        e.preventDefault();
        RoleTabs.show(roleTabs, roleCards, next);
        roleTabs[roleIds.indexOf(next)].focus();
      });
    });
    const shownRole = () => {
      const tab = roleTabs.find((each) => each.getAttribute('aria-selected') === 'true');
      return tab ? tab.dataset.roleTab : null;
    };
    const changeRole = (method, url, body, undo, select) => {
      rolesError.hidden = true;
      return jsonRequest(method, url, body)
        .then((made) => {
          const keep = select ? made.id : shownRole();
          if (keep) NewRoleMemo.keep(keep);
          return refresh().catch(failed(rolesError, 'The role changed but the lists did not refresh: '));
        }, (ex) => {
          if (undo) undo();
          failed(rolesError, 'Could not change the role: ')(ex);
        });
    };
    const roleUrl = (card) => `/api/v1/agent-roles/${encodeURIComponent(card.dataset.roleId)}`;
    if (!permissionCatalog) {
      permissionCatalog = loadJson('/api/v1/auth/permissions').catch((ex) => {
        permissionCatalog = null;
        throw ex;
      });
    }
    permissionCatalog.then((catalog) => {
      pane.querySelectorAll('.role-card').forEach((card) => {
        const picker = mountPermissionPicker(card.querySelector('.role-picker'), catalog, [], { actAs: false });
        picker.start(card.dataset.permissions.split(','));
        rolePickers[card.dataset.roleId] = { catalog, picker };
      });
      const freshPicker = mountPermissionPicker(freshCard.querySelector('.role-picker'), catalog, [], { actAs: false });
      freshPicker.start([]);
      rolePickers.new = { catalog, picker: freshPicker };
    }).catch(failed(rolesError, 'Could not load permissions: '));
    document.getElementById('roles-standard').addEventListener('click', () => {
      changeRole('POST', '/api/v1/agent-roles/standard', { boards: [] });
    });
    freshCard.querySelector('.role-create').addEventListener('click', () => {
      const loaded = rolePickers.new;
      if (!loaded) return;
      changeRole('POST', '/api/v1/agent-roles', RoleForm.body(
        freshCard.querySelector('.role-name-input').value, loaded.catalog, loaded.picker.held(),
        freshCard.querySelector('.role-all-input').checked), undefined, true);
    });
    pane.querySelectorAll('.role-card').forEach((card) => {
      const name = card.dataset.name;
      card.querySelector('.role-save').addEventListener('click', () => {
        const loaded = rolePickers[card.dataset.roleId];
        if (!loaded) return;
        changeRole('PATCH', roleUrl(card), RoleForm.body(
          card.querySelector('.role-name-input').value, loaded.catalog, loaded.picker.held(),
          card.querySelector('.role-all-input').checked));
      });
      const addMissing = card.querySelector('.role-add-missing');
      if (addMissing) {
        addMissing.addEventListener('click', () => {
          const loaded = rolePickers[card.dataset.roleId];
          if (!loaded) return;
          const held = RoleForm.withMissing(card.dataset.permissions.split(','), addMissing.dataset.missing.split(','));
          changeRole('PATCH', roleUrl(card), RoleForm.body(name, loaded.catalog, held));
        });
      }
      card.querySelector('.role-revoke-all').addEventListener('click', () => {
        confirmThen('Revoke all tokens',
          `Revoke every live token issued as "${name}"? Anything using them will stop working.`,
          'Revoke', () => changeRole('POST', `${roleUrl(card)}/revoke-tokens`));
      });
      card.querySelector('.role-delete').addEventListener('click', () => {
        confirmThen('Delete role',
          `Delete the role "${name}" and revoke every token issued as it? This cannot be undone.`,
          'Delete', () => changeRole('DELETE', roleUrl(card)));
      });
      card.querySelectorAll('.role-board input').forEach((box) => {
        const boardUrl = `${roleUrl(card)}/boards/${encodeURIComponent(box.dataset.boardId)}`;
        box.addEventListener('change', () => {
          if (box.checked) { changeRole('PUT', boardUrl, undefined, () => { box.checked = false; }); return; }
          box.checked = true;
          const tokenBoards = Array.from(card.querySelectorAll('.role-token-table tbody tr'), (row) => row.dataset.boards);
          const count = TokenForm.reachingTokens(tokenBoards, box.dataset.boardId);
          confirmThen('Remove board',
            TokenForm.removeBoardMessage(name, box.dataset.boardName, count),
            'Remove', () => changeRole('DELETE', boardUrl));
        });
      });
    });
  }

  function wireTokenCreatedDialog() {
    const overlay = document.getElementById('token-created-dialog');
    const value = document.getElementById('token-created-value');
    const copy = document.getElementById('token-copy');
    const done = document.getElementById('token-created-done');
    const close = () => {
      overlay.hidden = true;
      value.textContent = '';
      document.getElementById('token-create-submit').focus();
    };
    copy.addEventListener('click', () => {
      if (navigator.clipboard) navigator.clipboard.writeText(value.textContent);
    });
    done.addEventListener('click', close);
    overlay.addEventListener('keydown', (e) => {
      if (e.key !== 'Escape') return;
      e.stopPropagation();
      close();
    });
    return {
      open: (raw) => {
        value.textContent = raw;
        overlay.hidden = false;
        copy.focus();
      },
    };
  }

  function wireTimerForm(form, jsonRequest, failed) {
    const saved = document.getElementById('timer-saved');
    const error = document.getElementById('timer-error');
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      saved.hidden = true;
      error.hidden = true;
      const field = (name) => parseInt(form.elements[name].value, 10);
      jsonRequest('PUT', '/api/settings', {
        pomodoro_minutes: field('pomodoro_minutes'),
        short_break_minutes: field('short_break_minutes'),
        long_break_minutes: field('long_break_minutes'),
        long_break_every: field('long_break_every'),
        interrupt_reasons: form.elements.interrupt_reasons.value
          .split('\n').map((line) => line.trim()).filter((line) => line !== ''),
      }).then(() => { saved.hidden = false; })
        .catch(failed(error, 'Could not save the timer settings: '));
    });
  }

  function wireExpiredTokens() {
    const button = document.getElementById('token-expired-toggle');
    if (!button) return;
    const box = document.getElementById('token-expired-list');
    const count = button.dataset.count;
    let shown = false;
    let loading = false;
    const cell = (row, text) => {
      const td = document.createElement('td');
      td.textContent = text;
      row.appendChild(td);
    };
    const draw = (tokens) => {
      const table = document.createElement('table');
      table.className = 'bshell-table token-table';
      const head = document.createElement('tr');
      ['Name', 'Token', 'Scope', 'Expired'].forEach((title) => {
        const th = document.createElement('th');
        th.textContent = title;
        head.appendChild(th);
      });
      table.appendChild(head);
      tokens.forEach((token) => {
        const row = document.createElement('tr');
        cell(row, token.name);
        cell(row, token.prefix + '…' + token.last4);
        cell(row, token.scopes.join(', '));
        cell(row, new Date(token.expires_at * 1000).toISOString().slice(0, 10));
        table.appendChild(row);
      });
      box.textContent = '';
      box.appendChild(table);
    };
    button.addEventListener('click', () => {
      if (shown) {
        box.textContent = '';
        button.textContent = 'Show expired (' + count + ')';
        shown = false;
        return;
      }
      if (loading) return;
      loading = true;
      fetch('/api/v1/auth/tokens?include_expired=true', { credentials: 'same-origin' })
        .then((res) => {
          if (!res.ok) throw new Error('HTTP ' + res.status);
          return res.json();
        })
        .then((tokens) => {
          const live = new Set(Array.from(document.querySelectorAll('#token-list tr[data-id]'))
            .map((row) => row.dataset.id));
          draw(tokens.filter((token) => !live.has(token.id)));
          button.textContent = 'Hide expired (' + count + ')';
          shown = true;
        })
        .catch((ex) => { box.textContent = 'Could not load the expired tokens: ' + ex.message; })
        .finally(() => { loading = false; });
    });
  }

  pages['settings'] = function () {
    wireExpiredTokens();
    var panes = document.querySelectorAll('.settings-pane');
    var navItems = document.querySelectorAll('.bshell-nav-item');
    var tokenTabs = document.querySelectorAll('[data-tk-tab]');
    function showTokenTab(name) {
      tokenTabs.forEach(function (tab) {
        var on = tab.getAttribute('data-tk-tab') === name;
        tab.setAttribute('aria-selected', on ? 'true' : 'false');
        tab.tabIndex = on ? 0 : -1;
      });
      TokenTabs.names.forEach(function (tabName) {
        document.getElementById('tk-panel-' + tabName).hidden = tabName !== name;
      });
    }
    function chooseTokenTab(name) {
      showTokenTab(name);
      history.replaceState(null, '', TokenTabs.toHash(name));
    }
    tokenTabs.forEach(function (tab) {
      tab.addEventListener('click', function () { chooseTokenTab(tab.getAttribute('data-tk-tab')); });
      tab.addEventListener('keydown', function (e) {
        if (e.metaKey || e.ctrlKey || e.altKey) return;
        var next = TokenTabs.step(tab.getAttribute('data-tk-tab'), e.key);
        if (next === null) return;
        e.preventDefault();
        chooseTokenTab(next);
        document.getElementById('tk-tab-' + next).focus();
      });
    });
    function showPane() {
      var id = TokenTabs.paneOf(location.hash);
      showTokenTab(TokenTabs.fromHash(location.hash));
      var known = false;
      panes.forEach(function (p) { if (p.id === id) known = true; });
      if (!known) id = 'profile';
      panes.forEach(function (p) { p.hidden = p.id !== id; });
      navItems.forEach(function (a) { a.classList.toggle('bshell-nav-active', a.dataset.pane === id); });
    }
    window.addEventListener('hashchange', showPane);
    showPane();
    var profileForm = document.getElementById('profile-form');
    var profileError = document.getElementById('profile-error');
    var profileSaved = document.getElementById('profile-saved');
    profileForm.addEventListener('submit', function (e) {
      e.preventDefault();
      profileError.hidden = true;
      profileSaved.hidden = true;
      fetch('/api/settings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ full_name: document.getElementById('profile-full-name').value }),
      }).then(function (r) {
        if (!r.ok) throw new Error('HTTP ' + r.status);
        profileSaved.hidden = false;
      }).catch(function (ex) {
        profileError.textContent = 'Could not save the full name: ' + ex.message;
        profileError.hidden = false;
      });
    });
    const accountImport = document.getElementById('account-import');
    const accountImportResult = document.getElementById('account-import-result');
    accountImport.addEventListener('click', () => {
      const file = document.getElementById('account-import-file').files[0];
      accountImportResult.hidden = true;
      if (!file) {
        accountImportResult.textContent = 'Choose an account archive first.';
        accountImportResult.hidden = false;
        return;
      }
      accountImport.disabled = true;
      fetch('/api/account/import', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: file,
      }).then((r) => {
        if (r.ok) return location.reload();
        return r.text().then((text) => {
          let message = text;
          try { message = JSON.parse(text).message || text; } catch (ignored) { message = text; }
          throw new Error(message || ('HTTP ' + r.status));
        });
      }).catch((ex) => {
        accountImport.disabled = false;
        accountImportResult.textContent = 'Could not import the account archive: ' + ex.message;
        accountImportResult.hidden = false;
      });
    });
    document.getElementById('time-zone-value').textContent =
      Intl.DateTimeFormat().resolvedOptions().timeZone;
    var dateTimeError = document.getElementById('date-time-error');
    const bindDialogOpeners = (root) => {
      root.querySelectorAll('[data-open-dialog]').forEach(function (button) {
        button.addEventListener('click', function () {
          dateTimeError.hidden = true;
          document.getElementById(button.dataset.openDialog).hidden = false;
        });
      });
    };
    bindDialogOpeners(document);
    var showTips = document.getElementById('show-tips');
    showTips.addEventListener('change', function () {
      fetch('/api/settings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ show_tips: showTips.checked }),
      }).then(function (r) {
        if (!r.ok) throw new Error('HTTP ' + r.status);
      }).catch(function (ex) {
        showTips.checked = !showTips.checked;
        profileError.textContent = 'Could not save the tips setting: ' + ex.message;
        profileError.hidden = false;
      });
    });
    document.querySelectorAll('.date-time-form').forEach(function (form) {
      form.addEventListener('submit', function (e) {
        e.preventDefault();
        var patch = {};
        patch[form.dataset.setting] = form.elements[form.dataset.setting].value;
        fetch('/api/settings', {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          credentials: 'same-origin',
          body: JSON.stringify(patch),
        }).then(function (r) {
          if (!r.ok) throw new Error('HTTP ' + r.status);
          form.closest('.dlg-overlay').hidden = true;
          const rebind = (element) => bindDialogOpeners(element);
          return swapFromPage('/settings', presentIds(['time-format-value', 'week-start-value', 'account-btn']), rebind);
        }).catch(function (ex) {
          form.closest('.dlg-overlay').hidden = true;
          dateTimeError.textContent = 'Could not save the setting: ' + ex.message;
          dateTimeError.hidden = false;
        });
      });
    });
    var avatarDialog = document.getElementById('avatar-dialog');
    var avatarForm = document.getElementById('avatar-form');
    var avatarError = document.getElementById('avatar-error');
    function avatarKind() {
      return avatarForm.elements['avatar-kind'].value;
    }
    function showAvatarFields() {
      document.getElementById('avatar-text-fields').hidden = avatarKind() !== 'text';
      document.getElementById('avatar-image-fields').hidden = avatarKind() !== 'image';
    }
    avatarForm.querySelectorAll('input[name="avatar-kind"]').forEach(function (radio) {
      radio.addEventListener('change', showAvatarFields);
    });
    showAvatarFields();
    document.getElementById('avatar-change').addEventListener('click', function () {
      avatarError.hidden = true;
      avatarDialog.hidden = false;
    });
    function avatarSaveFailed(ex) {
      avatarError.textContent = 'Could not save the avatar: ' + ex.message;
      avatarError.hidden = false;
    }
    function avatarSaved(r) {
      if (r.ok) {
        avatarDialog.hidden = true;
        return swapFromPage('/settings', presentIds(['avatar-preview', 'account-btn']), () => {});
      }
      return r.json().catch(function () { return {}; }).then(function (body) {
        throw new Error(body.message || ('HTTP ' + r.status));
      });
    }
    avatarForm.addEventListener('submit', function (e) {
      e.preventDefault();
      avatarError.hidden = true;
      if (avatarKind() === 'text') {
        fetch('/api/settings', {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          credentials: 'same-origin',
          body: JSON.stringify({
            avatar: {
              text: document.getElementById('avatar-text').value,
              text_color: document.getElementById('avatar-text-color').value,
              background: document.getElementById('avatar-background').value,
            },
          }),
        }).then(avatarSaved).catch(avatarSaveFailed);
        return;
      }
      var file = document.getElementById('avatar-file').files[0];
      if (!file) {
        avatarSaveFailed(new Error('select an image file'));
        return;
      }
      fetch('/api/avatar', {
        method: 'PUT',
        headers: { 'Content-Type': file.type },
        credentials: 'same-origin',
        body: file,
      }).then(avatarSaved).catch(avatarSaveFailed);
    });
    var toggles = document.querySelectorAll('.notification-toggle');
    var notificationError = document.getElementById('notification-error');
    toggles.forEach(function (toggle) {
      toggle.addEventListener('change', function () {
        var muted = [];
        toggles.forEach(function (other) { if (!other.checked) muted.push(other.dataset.kind); });
        notificationError.hidden = true;
        fetch('/api/settings', {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          credentials: 'same-origin',
          body: JSON.stringify({ muted_notifications: muted }),
        }).then(function (r) {
          if (!r.ok) throw new Error('HTTP ' + r.status);
        }).catch(function (ex) {
          toggle.checked = !toggle.checked;
          notificationError.textContent = 'Could not save the notification setting: ' + ex.message;
          notificationError.hidden = false;
        });
      });
    });
    var form = document.getElementById('token-create-form');
    const tokenDialog = wireTokenCreatedDialog();
    var err = document.getElementById('token-error');
    function showError(msg) { err.textContent = msg; err.hidden = false; }
    const allBox = document.getElementById('token-all');
    const issuesRootsBox = document.getElementById('token-issues-roots');
    const issuesRootsLabel = document.getElementById('token-issues-roots-label');
    const syncIssuesRoots = () => {
      issuesRootsLabel.hidden = !allBox.checked;
      if (!allBox.checked) issuesRootsBox.checked = false;
    };
    allBox.addEventListener('change', syncIssuesRoots);
    var catalog = [];
    var pickerBox = document.getElementById('token-picker');
    var picker = null;
    var roles = [];
    var boardPicker = mountBoardPicker(document.getElementById('token-boards'));
    var expiryMenu = mountChoiceMenu(document.getElementById('token-expiry'));
    const lifetimeMenu = mountChoiceMenu(document.getElementById('token-lifetime'), TokenForm.lifetimeDefaultHours,
      TokenForm.lifetimeChoices, TokenForm.lifetimeField);
    function renderCatalog(items) {
      catalog = items;
      picker = mountPermissionPicker(pickerBox, catalog, roles);
      picker.reset();
    }
    const loadCatalog = () => {
      pickerBox.textContent = '';
      pickerBox.appendChild(pickerEl('p', 'settings-hint', 'Loading permissions…'));
      return loadJson('/api/v1/auth/permissions')
        .then(renderCatalog)
        .catch((ex) => TokenForm.showLoadFailure(document, pickerBox, 'permissions', ex, loadCatalog));
    };
    const boardsStatus = document.getElementById('token-boards-status');
    const loadBoards = () => {
      boardsStatus.textContent = '';
      return fetch('/api/boards', { headers: { 'Accept': 'application/json' } })
        .then((r) => {
          if (!r.ok) throw new Error('HTTP ' + r.status);
          return r.json();
        })
        .then((boards) => boardPicker.setBoards(boards))
        .catch((ex) => TokenForm.showLoadFailure(document, boardsStatus, 'boards', ex, loadBoards));
    };
    const loadTokenRoles = () => TokenForm.loadRoles(() => loadJson('/api/v1/agent-roles'))
      .then((found) => {
        roles = found.roles;
        if (found.error) showError(found.error);
      });
    const reloadTokenRoles = () => loadTokenRoles().then(() => { if (picker) renderCatalog(catalog); });
    loadTokenRoles().then(loadCatalog);
    loadBoards();
    form.addEventListener('submit', function (e) {
      e.preventDefault();
      err.hidden = true;
      var chosen = boardPicker.value();
      var only = chosen !== null;
      var request = TokenForm.body(catalog, {
        name: document.getElementById('token-name').value.trim(),
        ticked: picker ? picker.held() : [],
        roleId: picker ? picker.roleId() : null,
        boards: chosen,
        expiryDays: expiryMenu.value(),
        childLifetimeHours: lifetimeMenu.value(),
        issuesRoots: TokenForm.optIn(allBox.checked, issuesRootsBox.checked),
      });
      if (allBox.checked) {
        delete request.permissions;
        request.preset = 'all';
      }
      if (request.permissions && !request.permissions.length) { showError('Tick at least one permission.'); return; }
      if (only && !request.boards.length) { showError('Pick at least one board.'); return; }
      window.pombPasskey.fetch('/api/v1/auth/tokens', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(request),
      }).then(function (r) {
        if (!r.ok) return r.text().then(function (t) { throw new Error(t || ('HTTP ' + r.status)); });
        return r.json();
      }).then(function (data) {
        form.reset();
        syncIssuesRoots();
        boardPicker.reset();
        picker.reset();
        expiryMenu.reset();
        lifetimeMenu.reset();
        tokenDialog.open(data.raw_token);

        // Refresh the Active tokens list in place instead of a delayed full-page reload,
        // so the one-time secret in the dialog stays visible.
        refreshTokenList();
      }).catch(function (ex) { showError('Could not create token: ' + ex.message); });
    });
    var inspectForm = document.getElementById('token-inspect-form');
    var inspectError = document.getElementById('token-inspect-error');
    var inspectResult = document.getElementById('token-inspect-result');
    inspectForm.addEventListener('submit', function (e) {
      e.preventDefault();
      inspectError.hidden = true;
      inspectResult.hidden = true;
      var input = document.getElementById('token-inspect-input');
      fetch('/api/v1/auth/tokens/inspect', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
        body: JSON.stringify({ token: input.value.trim() }),
      }).then(function (r) {
        if (r.status === 404) throw new Error('no such token on this account');
        if (!r.ok) throw new Error('HTTP ' + r.status);
        return r.json();
      }).then(function (data) {
        TokenInspect.fill(document, data);
        inspectResult.hidden = false;
        input.value = '';
      }).catch(function (ex) {
        inspectError.textContent = 'Could not inspect the token: ' + ex.message;
        inspectError.hidden = false;
      });
    });

    // Re-fetch the server-rendered token list and swap it in, so the
    // new token appears immediately without losing the one-time secret.
    const rolesDeps = { jsonRequest, failed, refresh: swapSettingsLists };
    function swapSettingsLists() {
      const rebind = (element, id) => {
        bindTokenRevokeButtons(element);
        if (id === 'agent-roles') {
          wireAgentRoles(element, rolesDeps);
          reloadTokenRoles();
        } else {
          bindTokenSort(element);
        }
      };
      return swapFromPage('/settings', presentIds(['token-list', 'agent-roles']), rebind);
    }
    function refreshTokenList() {
      return swapSettingsLists()
        .catch(function (ex) { showError('Could not refresh token list: ' + ex.message); });
    }
    const confirmTokenRevoke = (title, message, url, failure) => {
      document.getElementById('confirm-title').textContent = title;
      document.getElementById('confirm-message').textContent = message;
      const okBtn = document.getElementById('confirm-ok');
      okBtn.textContent = 'Revoke';

      // Replace the button to drop any previously attached listeners.
      const fresh = okBtn.cloneNode(true);
      okBtn.parentNode.replaceChild(fresh, okBtn);
      fresh.addEventListener('click', () => {
        document.getElementById('confirm-dialog').hidden = true;
        fetch(url, { method: 'DELETE' })
          .then((r) => {
            if (!r.ok) throw new Error(`HTTP ${r.status}`);
            return refreshTokenList();
          })
          .catch((ex) => showError(failure + ex.message));
      });
      document.getElementById('confirm-dialog').hidden = false;
      fresh.focus();
    };
    function bindTokenRevokeButtons(root) {
      root.querySelectorAll('.token-owner-mark').forEach((btn) => {
        btn.addEventListener('click', () => {
          const marking = btn.dataset.marked !== 'true';
          if (marking && !window.confirm('Let this token answer and comment as you? Mark only an integration you approve, such as Muse.')) return;
          window.pombPasskey.fetch(`/api/v1/auth/tokens/${encodeURIComponent(btn.dataset.id)}`, {
            method: 'PATCH',
            credentials: 'same-origin',
            headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
            body: JSON.stringify({ owner_integration: marking }),
          })
            .then((r) => {
              if (!r.ok) throw new Error(`HTTP ${r.status}`);
              return refreshTokenList();
            })
            .catch((ex) => showError('Could not change the mark: ' + ex.message));
        });
      });
      root.querySelectorAll('.token-revoke').forEach((btn) => {
        btn.addEventListener('click', () => {
          confirmTokenRevoke(
            'Revoke token',
            `Revoke token "${btn.dataset.name}"? Anything using it will stop working.`,
            `/api/v1/auth/tokens/${encodeURIComponent(btn.dataset.id)}`,
            'Could not revoke token: ');
        });
      });
      root.querySelectorAll('.token-revoke-children').forEach((btn) => {
        btn.addEventListener('click', () => {
          confirmTokenRevoke(
            'Revoke all children',
            `Revoke every child token of "${btn.dataset.name}"? Anything using them will stop working.`,
            `/api/v1/auth/tokens/${encodeURIComponent(btn.dataset.id)}/children`,
            'Could not revoke the children: ');
        });
      });
    }
    bindTokenRevokeButtons(document);
    function bindTokenSort(root) {
      var table = root.querySelector('#token-table');
      if (!table) return;
      var heads = table.querySelectorAll('th[data-sort-col]');
      var state = null;
      heads.forEach(function (th) {
        th.querySelector('.token-sort').addEventListener('click', function () {
          state = TokenSort.toggle(state, th.getAttribute('data-sort-col'));
          var body = table.tBodies[0];
          var trs = Array.prototype.slice.call(body.rows);
          var rows = trs.map(function (tr) {
            var row = { tr: tr, id: tr.getAttribute('data-id') || '', parent: tr.getAttribute('data-parent') || '' };
            TokenSort.columns.forEach(function (column, i) {
              var cell = tr.cells[i];
              row[column] = TokenSort.numeric.indexOf(column) >= 0 ? cell.getAttribute('data-sort') : cell.textContent.trim();
            });
            return row;
          });
          TokenSort.group(rows, state.column, state.direction).forEach(function (row) { body.appendChild(row.tr); });
          heads.forEach(function (other) {
            other.setAttribute('aria-sort', other === th ? state.direction : 'none');
          });
        });
      });
    }
    bindTokenSort(document);
    document.querySelectorAll('[data-pane-tabs]').forEach((group) => {
      const pane = group.closest('.settings-pane');
      const paneTabs = Array.from(group.querySelectorAll('[data-pane-tab]'));
      const panePanels = Array.from(pane.querySelectorAll('[data-pane-panel]'));
      const paneIds = paneTabs.map((tab) => tab.dataset.paneTab);
      const paneForm = group.closest('form');
      const paneStart = PaneHash.sub(location.hash, pane.id, paneIds);
      if (paneStart !== null) PaneTabs.show(paneTabs, panePanels, paneStart);
      if (paneForm) {
        paneForm.addEventListener('invalid', (e) => {
          const owner = PaneTabs.owner(e.target);
          if (owner !== null) PaneTabs.show(paneTabs, panePanels, owner);
        }, true);
      }
      paneTabs.forEach((tab) => {
        tab.addEventListener('click', () => PaneTabs.show(paneTabs, panePanels, tab.dataset.paneTab));
        tab.addEventListener('keydown', (e) => {
          if (e.metaKey || e.ctrlKey || e.altKey) return;
          const next = TabKeys.step(paneIds, tab.dataset.paneTab, e.key);
          if (next === null) return;
          e.preventDefault();
          PaneTabs.show(paneTabs, panePanels, next);
          paneTabs[paneIds.indexOf(next)].focus();
        });
      });
    });
    const rolesPane = document.getElementById('agent-roles');
    if (rolesPane) wireAgentRoles(rolesPane, rolesDeps);
    var passkeyError = document.getElementById('passkey-error');
    const bindPasskeyRemove = (root) => {
      root.querySelectorAll('.passkey-remove').forEach(function (btn) {
        btn.addEventListener('click', function () {
          document.getElementById('confirm-title').textContent = 'Remove passkey';
          document.getElementById('confirm-message').textContent =
            'Remove passkey "' + btn.dataset.name + '"? It will no longer sign you in.';
          var okBtn = document.getElementById('confirm-ok');
          var fresh = okBtn.cloneNode(true);
          fresh.textContent = 'Remove';
          okBtn.parentNode.replaceChild(fresh, okBtn);
          fresh.addEventListener('click', function () {
            document.getElementById('confirm-dialog').hidden = true;
            window.pombPasskey.attempt(passkeyError, 'Could not remove passkey: ', function () {
              return window.pombPasskey.remove(btn.dataset.id).then(swapPasskeys);
            }, false);
          });
          document.getElementById('confirm-dialog').hidden = false;
          fresh.focus();
        });
      });
    };
    const bindSessionRevoke = (root) => {
      root.querySelectorAll('.session-revoke').forEach(function (btn) {
        btn.addEventListener('click', function () {
          var result = document.getElementById('session-revoke-result');
          jsonRequest('DELETE', '/api/v1/auth/sessions/' + encodeURIComponent(btn.dataset.id))
            .then(function () { btn.closest('tr').remove(); })
            .catch(failed(result, 'Could not revoke the session: '));
        });
      });
    };
    const swapPasskeys = () => {
      const rebind = (element, id) => {
        if (id === 'passkey-list') bindPasskeyRemove(element);
        else bindSessionRevoke(element);
      };
      return swapFromPage('/settings', presentIds(['passkey-list', 'sessions-table']), rebind);
    };
    var passkeyForm = document.getElementById('passkey-add-form');
    if (passkeyForm) {
      passkeyForm.addEventListener('submit', function (e) {
        e.preventDefault();
        var finish = { name: document.getElementById('passkey-name').value.trim() };
        window.pombPasskey.attempt(passkeyError, 'Could not add passkey: ', function () {
          return window.pombPasskey.register('/api/v1/auth/passkeys/options', '/api/v1/auth/passkeys', {}, finish)
            .then(swapPasskeys)
            .then(() => { document.getElementById('passkey-name').value = ''; });
        });
      });
    }
    bindPasskeyRemove(document);
    bindSessionRevoke(document);
    var signOutOthers = document.getElementById('sign-out-others');
    if (signOutOthers) {
      signOutOthers.addEventListener('click', function () {
        var result = document.getElementById('sign-out-others-result');
        jsonRequest('POST', '/api/v1/auth/sessions/sign-out-others')
          .then(function (data) {
            result.textContent = data.ended === 1
              ? 'Signed out 1 other session.'
              : 'Signed out ' + data.ended + ' other sessions.';
            result.hidden = false;
          })
          .catch(failed(result, 'Could not sign out other sessions: '));
      });
    }
    function jsonRequest(method, url, body) {
      return window.pombPasskey.fetch(url, {
        method: method,
        headers: { 'Content-Type': 'application/json' },
        body: body === undefined ? undefined : JSON.stringify(body),
      }).then(function (r) {
        if (!r.ok) return r.text().then(function (t) { throw new Error(t || ('HTTP ' + r.status)); });
        return r.json();
      });
    }
    function failed(element, prefix) {
      return function (ex) { element.textContent = prefix + ex.message; element.hidden = false; };
    }
    wireTimerForm(document.getElementById('timer-form'), jsonRequest, failed);
    const backupError = document.getElementById('backup-error');
    const backupSaved = document.getElementById('backup-saved');
    const bindUnnamedRemove = (root) => {
      root.querySelectorAll('#unnamed-remove').forEach(function (unnamedRemove) {
        unnamedRemove.addEventListener('click', function () {
          var button = this;
          var unnamedBox = document.getElementById('unnamed-files');
          document.getElementById('confirm-title').textContent = 'Remove unnamed files';
          document.getElementById('confirm-message').textContent =
            'Delete ' + unnamedBox.dataset.count + ' attachment files (' + unnamedBox.dataset.size +
            ') that no task names? This cannot be undone.';
          var okBtn = document.getElementById('confirm-ok');
          okBtn.textContent = 'Remove';
          var fresh = okBtn.cloneNode(true);
          okBtn.parentNode.replaceChild(fresh, okBtn);
          fresh.addEventListener('click', function () {
            document.getElementById('confirm-dialog').hidden = true;
            button.disabled = true;
            backupSaved.hidden = true;
            backupError.hidden = true;
            jsonRequest('DELETE', '/api/v1/backups/unnamed-files')
              .then(swapBackups)
              .catch(function (ex) { button.disabled = false; failed(backupError, 'Could not remove the files: ')(ex); });
          });
          document.getElementById('confirm-dialog').hidden = false;
          fresh.focus();
        });
      });
    };
    const swapBackups = () => {
      const rebind = (element) => bindUnnamedRemove(element);
      return swapFromPage('/settings', presentIds(['backup-last', 'backup-list', 'unnamed-files']), rebind);
    };
    var backupForm = document.getElementById('backup-settings-form');
    if (backupForm) {
      backupForm.addEventListener('submit', function (e) {
        e.preventDefault();
        backupSaved.hidden = true;
        backupError.hidden = true;
        jsonRequest('PUT', '/api/v1/backups/settings', {
          enabled: document.getElementById('backup-enabled').checked,
          interval_hours: parseInt(document.getElementById('backup-interval').value, 10),
          keep: parseInt(document.getElementById('backup-keep').value, 10),
        }).then(() => { backupSaved.hidden = false; })
          .catch(failed(backupError, 'Could not save backup settings: '));
      });
      document.getElementById('backup-now').addEventListener('click', function () {
        var button = this;
        button.disabled = true;
        backupSaved.hidden = true;
        backupError.hidden = true;
        jsonRequest('POST', '/api/v1/backups')
          .then(swapBackups)
          .then(() => { button.disabled = false; })
          .catch(function (ex) { button.disabled = false; failed(backupError, 'Could not back up: ')(ex); });
      });
    }
    bindUnnamedRemove(document);
    var storageForm = document.getElementById('storage-form');
    if (storageForm) {
      var storageError = document.getElementById('storage-error');
      const storageSaved = document.getElementById('storage-saved');
      storageForm.addEventListener('submit', function (e) {
        e.preventDefault();
        storageError.hidden = true;
        storageSaved.hidden = true;
        var max = storageForm.dataset.maxDatabaseMib;
        const rate = (id) => parseInt(document.getElementById(id).value, 10);
        jsonRequest('PUT', '/api/v1/admin/settings', {
          limits: {
            token_burst: rate('storage-token-burst'),
            token_per_second: rate('storage-token-per-second'),
            account_burst: rate('storage-account-burst'),
            account_per_second: rate('storage-account-per-second'),
            ip_per_minute: rate('storage-ip-per-minute'),
          },
          disk: {
            max_database_mib: max === '' ? null : parseInt(max, 10),
            min_free_mib: parseInt(document.getElementById('storage-min-free').value, 10),
            max_attachment_mib: parseInt(document.getElementById('storage-max-attachment').value, 10),
          },
          send_floor_kib: rate('storage-send-floor'),
        }).then(() => { storageSaved.hidden = false; })
          .catch(failed(storageError, 'Could not save storage settings: '));
      });
    }
    var recoveryButton = document.getElementById('recovery-regenerate');
    if (recoveryButton) {
      var recoveryError = document.getElementById('recovery-error');
      recoveryButton.addEventListener('click', function () {
        recoveryError.hidden = true;
        jsonRequest('POST', '/api/v1/account/recovery-code').then(function (data) {
          document.getElementById('recovery-created-value').textContent = data.recovery_code;
          document.getElementById('recovery-created').hidden = false;
          recoveryButton.textContent = 'Regenerate recovery code';
        }).catch(failed(recoveryError, 'Could not create a recovery code: '));
      });
    }
    var deleteForm = document.getElementById('account-delete-form');
    if (deleteForm) {
      var deleteError = document.getElementById('account-delete-error');
      deleteForm.addEventListener('submit', function (e) {
        e.preventDefault();
        deleteError.hidden = true;
        jsonRequest('POST', '/api/v1/account/delete', {
          handle: document.getElementById('account-delete-handle').value.trim(),
        }).then(function (data) { location.assign(data.redirect); })
          .catch(failed(deleteError, 'Could not delete the account: '));
      });
    }
  };

  pages['board-settings-estimate-unit'] = function () {
    'use strict';
    var button = document.getElementById('estimate-unit-switch');
    var error = document.getElementById('estimate-unit-error');
    var boardId = document.querySelector('.board-settings-page').dataset.boardId;
    button.addEventListener('click', function () {
      const toPoints = button.dataset.points === '1';
      error.hidden = true;
      fetch('/api/boards/' + encodeURIComponent(boardId) + '/config', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ estimate_in_points: toPoints }),
      }).then(function (res) {
        if (!res.ok) throw new Error('save failed');
        document.getElementById('estimate-unit-value').textContent = toPoints ? 'Points' : 'Hours';
        button.textContent = toPoints ? 'Switch to hours' : 'Switch to points';
        button.dataset.points = toPoints ? '0' : '1';
      }).catch(function () {
        error.textContent = 'Could not switch the estimation unit.';
        error.hidden = false;
      });
    });
  };

  pages['board-settings-numbering'] = function () {
    'use strict';
    var boardId = document.querySelector('.board-settings-page').dataset.boardId;
    var pageError = document.getElementById('numbering-error');
    function byId(id) { return document.getElementById(id); }
    function putNumbering(numbering, errorBox) {
      return fetch('/api/boards/' + encodeURIComponent(boardId) + '/config', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ numbering: numbering }),
      }).then(function (res) {
        if (res.ok) { window.location.reload(); return; }
        return res.json().catch(function () { return {}; }).then(function (body) {
          errorBox.textContent = body.message || 'Could not save the numbering.';
          errorBox.hidden = false;
        });
      });
    }
    function close(id) { byId(id).hidden = true; }

    var wizard = byId('numbering-wizard');
    if (byId('numbering-activate')) {
      var prefix = byId('numbering-wizard-prefix');
      var start = byId('numbering-wizard-start');
      var example = byId('numbering-wizard-example');
      var stepConfig = byId('numbering-step-config');
      var stepName = byId('numbering-step-name');
      var next = byId('numbering-wizard-next');
      var back = byId('numbering-wizard-back');
      var wizardError = byId('numbering-wizard-error');
      var onName = false;
      var showExample = function () {
        var first = parseInt(start.value, 10) || 1;
        var label = prefix.value.trim();
        example.textContent = 'Example: ' + label + '-' + first + ', ' + label + '-' + (first + 1);
      };
      var showStep = function (name) {
        onName = name;
        stepConfig.hidden = name;
        stepName.hidden = !name;
        back.hidden = !name;
        next.textContent = name ? 'Activate' : 'Next';
        wizardError.hidden = true;
      };
      prefix.addEventListener('input', showExample);
      start.addEventListener('input', showExample);
      byId('numbering-activate').addEventListener('click', function () {
        showExample();
        showStep(false);
        wizard.hidden = false;
        prefix.focus();
      });
      byId('numbering-wizard-cancel').addEventListener('click', function () { close('numbering-wizard'); });
      back.addEventListener('click', function () { showStep(false); });
      next.addEventListener('click', function () {
        if (!onName) {
          const startText = start.value.trim();
          let problem = null;
          if (!/^[A-Za-z0-9]{1,10}$/.test(prefix.value.trim())) {
            problem = 'the numbering prefix must be 1 to 10 letters or digits';
          } else if (startText !== '' && !(/^[0-9]+$/.test(startText) && parseInt(startText, 10) >= 1)) {
            problem = 'the start value must be a whole number from 1';
          }
          if (problem) {
            wizardError.textContent = problem;
            wizardError.hidden = false;
            return;
          }
          showStep(true);
          byId('numbering-wizard-name').focus();
          return;
        }
        const startValue = start.value.trim();
        putNumbering({
          name: byId('numbering-wizard-name').value,
          prefix: prefix.value.trim(),
          start: startValue === '' ? 1 : parseInt(startValue, 10),
        }, wizardError);
      });
    }

    var fieldKey = null;
    var fieldInput = byId('numbering-field-input');
    var fieldError = byId('numbering-field-error');
    function openField(key, title, label, value) {
      fieldKey = key;
      byId('numbering-field-title').textContent = title;
      byId('numbering-field-label').textContent = label;
      fieldInput.value = value;
      fieldError.hidden = true;
      byId('numbering-field-dialog').hidden = false;
      fieldInput.focus();
    }
    if (byId('numbering-rename')) {
      byId('numbering-rename').addEventListener('click', function () {
        openField('name', 'Rename numbering', 'Name', byId('numbering-name').textContent);
      });
      byId('numbering-edit-prefix').addEventListener('click', function () {
        openField('prefix', 'Edit prefix', 'Prefix', byId('numbering-prefix').textContent);
      });
      byId('numbering-field-cancel').addEventListener('click', function () { close('numbering-field-dialog'); });
      byId('numbering-field-save').addEventListener('click', function () {
        var change = {};
        change[fieldKey] = fieldInput.value;
        putNumbering(change, fieldError);
      });
      byId('numbering-delete').addEventListener('click', function () { byId('numbering-delete-dialog').hidden = false; });
      byId('numbering-delete-cancel').addEventListener('click', function () { close('numbering-delete-dialog'); });
      byId('numbering-delete-confirm').addEventListener('click', function () {
        close('numbering-delete-dialog');
        putNumbering(null, pageError);
      });
    }
  };

  pages['board-settings-due-time'] = function () {
    'use strict';
    const dialog = document.getElementById('due-time-dialog');
    const input = document.getElementById('due-time-input');
    const error = document.getElementById('due-time-error');
    const label = document.getElementById('due-time-label');
    const boardId = document.querySelector('.board-settings-page').dataset.boardId;
    const offsetSecs = Number(input.dataset.serverOffsetSecs);
    const localOf = (hhmm) => LocalTime.dueToLocal(hhmm, offsetSecs, Date.now());
    input.value = localOf(input.value);
    const close = () => { dialog.hidden = true; error.hidden = true; };
    document.getElementById('due-time-edit').addEventListener('click', (e) => {
      e.preventDefault();
      dialog.hidden = false;
      input.focus();
    });
    document.getElementById('due-time-cancel').addEventListener('click', close);
    document.getElementById('due-time-save').addEventListener('click', () => {
      fetch('/api/boards/' + encodeURIComponent(boardId) + '/config', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ due_time: LocalTime.dueToServer(input.value, offsetSecs, Date.now()) }),
      }).then((res) => {
        if (!res.ok) throw new Error('save failed');
        return res.json();
      }).then((config) => {
        const parts = localOf(config.due_time).split(':');
        const now = new Date();
        label.textContent = LocalTime.clockOf(
          new Date(now.getFullYear(), now.getMonth(), now.getDate(), Number(parts[0]), Number(parts[1])), '');
        close();
      }).catch(() => {
        error.textContent = 'Invalid time.';
        error.hidden = false;
      });
    });
  };

  const CommitUrl = {
    check: (text) => {
      if (text === '') return '';
      if (!/^https?:\/\//.test(text)) return 'The URL must start with https:// or http://.';
      if (text.split('{hash}').length !== 2) return 'The URL must hold {hash} exactly once.';
      return '';
    },
  };

  pages['board-settings-commit-url'] = () => {
    const dialog = document.getElementById('commit-url-dialog');
    const input = document.getElementById('commit-url-input');
    const error = document.getElementById('commit-url-error');
    const label = document.getElementById('commit-url-label');
    const boardId = document.querySelector('.board-settings-page').dataset.boardId;
    let savedTemplate = input.value;
    const close = () => {
      dialog.hidden = true;
      error.hidden = true;
    };
    const fail = (text) => {
      error.textContent = text;
      error.hidden = false;
    };
    document.getElementById('commit-url-edit').addEventListener('click', (e) => {
      e.preventDefault();
      dialog.hidden = false;
      input.focus();
    });
    document.getElementById('commit-url-cancel').addEventListener('click', () => {
      input.value = savedTemplate;
      close();
    });
    document.getElementById('commit-url-save').addEventListener('click', () => {
      const text = input.value.trim();
      const problem = CommitUrl.check(text);
      if (problem) {
        fail(problem);
        return;
      }
      fetch('/api/boards/' + encodeURIComponent(boardId) + '/config', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ commit_url_template: text }),
      }).then((res) => {
        if (!res.ok) throw new Error('save failed');
        return res.json();
      }).then((config) => {
        const saved = config.commit_url_template || '';
        label.textContent = saved || 'Not set';
        savedTemplate = saved;
        input.value = saved;
        close();
      }).catch(() => {
        fail('The commit URL was not saved.');
      });
    });
  };

  pages['board-settings-stacking'] = () => {
    const select = document.getElementById('stacking-field-select');
    const error = document.getElementById('stacking-field-error');
    const boardId = document.querySelector('.board-settings-page').dataset.boardId;
    select.addEventListener('change', () => {
      const wanted = select.value;
      error.hidden = true;
      select.disabled = true;
      fetch('/api/boards/' + encodeURIComponent(boardId) + '/config', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ stacking_field: wanted }),
      }).then((res) => {
        if (!res.ok) throw new Error('save failed');
        return res.json();
      }).then((config) => {
        select.value = config.stacking_field || '';
      }).catch(() => {
        error.textContent = 'The stacking field was not saved.';
        error.hidden = false;
      }).finally(() => {
        select.disabled = false;
      });
    });
  };

  pages['board-settings-advanced'] = function () {
    'use strict';
    var boardId = document.querySelector('.board-settings-page').dataset.boardId;
    var box = document.getElementById('bin-permanent-delete');
    var error = document.getElementById('bin-permanent-delete-error');
    box.addEventListener('change', function () {
      var wanted = box.checked;
      error.hidden = true;
      box.disabled = true;
      fetch('/api/boards/' + encodeURIComponent(boardId) + '/config', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ bin_permanent_delete: wanted }),
      }).then(function (res) {
        if (!res.ok) throw new Error('save failed');
        box.disabled = false;
      }).catch(function () {
        box.checked = !wanted;
        box.disabled = false;
        error.textContent = 'Could not save the setting.';
        error.hidden = false;
      });
    });
    const countsBox = document.getElementById('show-card-counts');
    const countsError = document.getElementById('show-card-counts-error');
    countsBox.addEventListener('change', () => {
      const wanted = countsBox.checked;
      countsError.hidden = true;
      countsBox.disabled = true;
      fetch('/api/boards/' + encodeURIComponent(boardId) + '/config', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ show_card_counts: wanted }),
      }).then((res) => {
        if (!res.ok) throw new Error('save failed');
        countsBox.disabled = false;
      }).catch(() => {
        countsBox.checked = !wanted;
        countsBox.disabled = false;
        countsError.textContent = 'Could not save the setting.';
        countsError.hidden = false;
      });
    });
  };

  pages['board-settings-seats'] = function () {
    const boardId = document.querySelector('.board-settings-page').dataset.boardId;
    const table = document.getElementById('seat-table');
    const error = document.getElementById('seat-error');
    const nameInput = document.getElementById('seat-name');
    const roleSelect = document.getElementById('seat-role');
    function current() {
      return Array.from(table.querySelectorAll('tr[data-seat-name]')).map((row) => ({
        name: row.dataset.seatName,
        role: row.dataset.seatRole,
      }));
    }
    function save(seats) {
      error.hidden = true;
      fetch('/api/boards/' + encodeURIComponent(boardId) + '/seats', {
        method: 'PUT',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
        body: JSON.stringify({ seats: seats }),
      }).then((res) => {
        if (res.ok) {
          window.location.reload();
          return null;
        }
        return res.text().then((text) => {
          let message = text;
          try { message = JSON.parse(text).message || text; } catch (e) { /* plain text body */ }
          throw new Error(message || 'Could not save the seats.');
        });
      }).catch((e) => {
        error.textContent = e.message;
        error.hidden = false;
      });
    }
    document.getElementById('seat-add').addEventListener('click', () => {
      const name = nameInput.value.trim();
      if (!name) {
        error.textContent = 'A seat needs a name.';
        error.hidden = false;
        return;
      }
      save(current().concat([{ name: name, role: roleSelect.value }]));
    });
    table.addEventListener('click', (e) => {
      const button = e.target.closest('.seat-remove');
      if (!button || button.disabled) return;
      const row = button.closest('tr');
      save(current().filter((seat) => seat.name !== row.dataset.seatName));
    });
  };

  pages['board-settings-fields'] = function () {
    var boardId = document.querySelector('.board-settings-page').dataset.boardId;
    var errorBox = document.getElementById('bf-error');
    function send(method, url, body) {
      return fetch(url, {
        method: method,
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
        body: body === undefined ? undefined : JSON.stringify(body),
      }).then(function (res) {
        if (res.ok) return res;
        return res.text().then(function (text) {
          var message = text;
          try { message = JSON.parse(text).message || text; } catch (e) { /* plain text body */ }
          throw new Error(message || ('HTTP ' + res.status));
        });
      });
    }
    function showError(box, error) { box.textContent = error.message; box.hidden = false; }

    // One option per line, so an option may contain a comma.
    function splitOptions(text) {
      return text.split(/\r?\n/).map(function (s) { return s.trim(); }).filter(function (s) { return s; });
    }
    var COLUMN_KINDS = [['text', 'Text'], ['number', 'Number'], ['bool', 'Checkbox'],
      ['select', 'Select'], ['multiselect', 'Multiselect']];
    function hasOptions(kind) { return kind === 'select' || kind === 'multiselect'; }
    function columnField(text, control) {
      var label = document.createElement('label');
      label.appendChild(document.createTextNode(text));
      label.appendChild(control);
      return label;
    }
    function renumberColumns(box) {
      box.querySelectorAll('.bf-col').forEach(function (set, i) {
        set.querySelector('legend').textContent = 'Column ' + (i + 1);
        var remove = set.querySelector('.bf-col-remove');
        if (remove) remove.setAttribute('aria-label', 'Remove column ' + (i + 1));
      });
    }
    function addColumn(box, column, locked) {
      var set = document.createElement('fieldset');
      set.className = 'bf-col';
      set.appendChild(document.createElement('legend'));
      var key = document.createElement('input');
      key.type = 'text';
      key.name = 'column-key';
      key.value = column.key || '';
      key.maxLength = 64;
      key.placeholder = 'e.g. status';
      key.disabled = locked;
      var label = document.createElement('input');
      label.type = 'text';
      label.name = 'column-label';
      label.value = column.label || '';
      label.disabled = locked;
      var kind = document.createElement('select');
      kind.name = 'column-kind';
      COLUMN_KINDS.forEach(function (entry) {
        var option = document.createElement('option');
        option.value = entry[0];
        option.textContent = entry[1];
        kind.appendChild(option);
      });
      kind.value = column.kind || 'text';
      kind.disabled = locked;
      var options = document.createElement('textarea');
      options.name = 'column-options';
      options.rows = 3;
      options.placeholder = 'One per line';
      options.value = (column.options || []).join('\n');
      var optionsField = columnField('Options', options);
      var required = document.createElement('input');
      required.type = 'checkbox';
      required.name = 'column-required';
      required.checked = !!column.required;
      required.disabled = locked;
      var requiredField = columnField('', required);
      requiredField.className = 'check-label';
      requiredField.appendChild(document.createTextNode(' Required'));
      function syncOptions() { optionsField.hidden = !hasOptions(kind.value); }
      kind.addEventListener('change', syncOptions);
      syncOptions();
      set.appendChild(columnField('Key', key));
      set.appendChild(columnField('Label', label));
      set.appendChild(columnField('Kind', kind));
      set.appendChild(optionsField);
      set.appendChild(requiredField);
      if (!locked) {
        var remove = document.createElement('button');
        remove.type = 'button';
        remove.className = 'kf-btn kf-btn-danger bf-col-remove';
        remove.textContent = 'Remove';
        remove.addEventListener('click', function () {
          set.remove();
          renumberColumns(box);
        });
        set.appendChild(remove);
      }
      box.appendChild(set);
      renumberColumns(box);
    }
    function readColumns(box) {
      return Array.prototype.map.call(box.querySelectorAll('.bf-col'), function (set) {
        var column = {
          key: set.elements['column-key'].value.trim(),
          label: set.elements['column-label'].value,
          kind: set.elements['column-kind'].value,
          required: set.elements['column-required'].checked,
        };
        if (hasOptions(column.kind)) column.options = splitOptions(set.elements['column-options'].value);
        return column;
      });
    }
    function wireAddColumn(buttonId, box) {
      document.getElementById(buttonId).addEventListener('click', function () {
        addColumn(box, {}, false);
      });
    }
    var addColumns = document.getElementById('bf-add-columns');
    wireAddColumn('bf-add-column', addColumns);
    document.querySelector('#bf-add select[name="kind"]').addEventListener('change', function (event) {
      var isTable = event.target.value === 'table';
      document.getElementById('bf-add-columns-row').hidden = !isTable;
      document.getElementById('bf-add-options-row').hidden = isTable;
      if (isTable && !addColumns.children.length) addColumn(addColumns, {}, false);
    });
    document.getElementById('bf-add').addEventListener('submit', function (event) {
      event.preventDefault();
      var form = event.target;
      var body = {
        label: form.label.value,
        key: form.key.value.trim(),
        kind: form.kind.value,
        owner: form.owner.value,
        required: form.required.checked,
      };
      var options = splitOptions(form.options.value);
      if (body.kind === 'table') body.columns = readColumns(addColumns);
      else if (options.length) body.options = options;
      send('POST', '/api/boards/' + encodeURIComponent(boardId) + '/fields', body)
        .then(function () { window.location.reload(); })
        .catch(function (error) { showError(errorBox, error); });
    });

    // Styled in-page confirm instead of the browser dialog.
    var deleteOverlay = document.getElementById('bf-delete-overlay');
    var deleteId = null;
    document.querySelectorAll('.bf-delete').forEach(function (button) {
      button.addEventListener('click', function () {
        deleteId = button.dataset.fieldId;
        document.getElementById('bf-delete-name').textContent = button.dataset.label;
        deleteOverlay.hidden = false;
        document.getElementById('bf-delete-ok').focus();
      });
    });
    deleteOverlay.querySelectorAll('[data-close-dlg]').forEach(function (button) {
      button.addEventListener('click', function () { deleteOverlay.hidden = true; });
    });
    document.getElementById('bf-delete-ok').addEventListener('click', function () {
      deleteOverlay.hidden = true;
      send('DELETE', '/api/fields/' + encodeURIComponent(deleteId))
        .then(function () { window.location.reload(); })
        .catch(function (error) { showError(errorBox, error); });
    });
    var overlay = document.getElementById('bf-edit-overlay');
    var editId = null;
    var editKind = null;
    var editColumns = document.getElementById('bf-edit-columns');
    document.querySelectorAll('.bf-edit').forEach(function (button) {
      button.addEventListener('click', function () {
        editId = button.dataset.fieldId;
        editKind = button.dataset.kind;
        document.getElementById('bf-edit-label').value = button.dataset.label;
        editColumns.innerHTML = '';
        if (editKind === 'table') {
          JSON.parse(button.dataset.columns).forEach(function (column) {
            addColumn(editColumns, column, true);
          });
        }
        document.getElementById('bf-edit-columns-row').hidden = editKind !== 'table';
        document.getElementById('bf-edit-convert-row').hidden = editKind !== 'multiline';
        document.getElementById('bf-edit-options').value = button.dataset.options;
        document.getElementById('bf-edit-options-row').hidden = button.dataset.options === '';
        document.getElementById('bf-edit-required').checked = button.dataset.required === 'true';
        document.getElementById('bf-edit-error').hidden = true;
        overlay.hidden = false;
      });
    });
    overlay.querySelectorAll('[data-close-dlg]').forEach(function (button) {
      button.addEventListener('click', function () { overlay.hidden = true; });
    });
    document.getElementById('bf-edit-save').addEventListener('click', function () {
      var body = {
        label: document.getElementById('bf-edit-label').value,
        required: document.getElementById('bf-edit-required').checked,
      };
      if (!document.getElementById('bf-edit-options-row').hidden) {
        body.options = splitOptions(document.getElementById('bf-edit-options').value);
      }
      if (editKind === 'table') body.columns = readColumns(editColumns);
      send('PATCH', '/api/fields/' + encodeURIComponent(editId), body)
        .then(function () { window.location.reload(); })
        .catch(function (error) { showError(document.getElementById('bf-edit-error'), error); });
    });
    wireAddColumn('bf-edit-add-column', editColumns);
    var convertOverlay = document.getElementById('bf-convert-overlay');
    var convertColumns = document.getElementById('bf-convert-columns');
    var convertKind = null;
    function openConvert(kind) {
      convertKind = kind;
      var name = document.getElementById('bf-edit-label').value;
      var isTable = kind === 'table';
      document.getElementById('bf-convert-title').textContent = 'Convert to ' + kind;
      document.getElementById('bf-convert-note').textContent = isTable
        ? 'Convert "' + name + '" to a table? This is one way and cannot be undone. Each task\'s lines become rows in the first text column, and nothing is deleted.'
        : 'Convert "' + name + '" to a multiselect? This is one way and cannot be undone. Each task\'s distinct lines become its selected options, and every line that is not an option yet is added to the options.';
      convertColumns.innerHTML = '';
      if (isTable) addColumn(convertColumns, { key: 'line', label: 'Line', kind: 'text' }, false);
      document.getElementById('bf-convert-columns-row').hidden = !isTable;
      document.getElementById('bf-convert-options-row').hidden = isTable;
      document.getElementById('bf-convert-options').value = '';
      document.getElementById('bf-convert-error').hidden = true;
      overlay.hidden = true;
      convertOverlay.hidden = false;
      document.getElementById('bf-convert-ok').focus();
    }
    document.getElementById('bf-convert-table').addEventListener('click', function () { openConvert('table'); });
    document.getElementById('bf-convert-multiselect').addEventListener('click', function () { openConvert('multiselect'); });
    wireAddColumn('bf-convert-add-column', convertColumns);
    convertOverlay.querySelectorAll('[data-close-dlg]').forEach(function (button) {
      button.addEventListener('click', function () { convertOverlay.hidden = true; });
    });
    document.getElementById('bf-convert-ok').addEventListener('click', function () {
      var body = { kind: convertKind };
      if (convertKind === 'table') {
        body.columns = readColumns(convertColumns);
      } else {
        var options = splitOptions(document.getElementById('bf-convert-options').value);
        if (options.length) body.options = options;
      }
      send('PATCH', '/api/fields/' + encodeURIComponent(editId), body)
        .then(function () { window.location.reload(); })
        .catch(function (error) { showError(document.getElementById('bf-convert-error'), error); });
    });
  };

  pages['board-settings-copy'] = function () {
    'use strict';
    var boardId = document.querySelector('.settings-page').getAttribute('data-board-id');
    function showError(msg) {
      var el = document.getElementById('bc-error');
      el.textContent = msg;
      el.hidden = false;
    }
    function clearError() {
      document.getElementById('bc-error').hidden = true;
    }
    function sendColor(method, colorId, data) {
      clearError();
      var url = '/api/boards/' + encodeURIComponent(boardId) + '/colors' +
        (colorId ? '/' + encodeURIComponent(colorId) : '');
      return fetch(url, {
        method: method,
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify(data),
      }).then(function (res) {
        if (res.ok) return { ok: true };
        return res.json().catch(function () { return {}; }).then(function (body) {
          return { ok: false, message: body.message || 'Could not save color changes.' };
        });
      });
    }
    function patchColor(colorId, data) {
      return sendColor('PATCH', colorId, data).then(function (result) {
        if (!result.ok) showError(result.message);
        return result.ok;
      });
    }

    var contrastOverlay = document.getElementById('bc-contrast-overlay');
    function saveHex(method, colorId, data, hexInput, errorBox) {
      return sendColor(method, colorId, data).then(function (result) {
        if (result.ok) { window.location.reload(); return; }
        var suggested = /low contrast[^]*(#[0-9a-f]{6})\s*$/i.exec(result.message);
        if (!suggested) {
          errorBox.textContent = result.message;
          errorBox.hidden = false;
          return;
        }
        document.getElementById('bc-contrast-message').textContent = result.message + '?';
        contrastOverlay.hidden = false;
        document.getElementById('bc-contrast-ok').onclick = function () {
          contrastOverlay.hidden = true;
          hexInput.value = suggested[1];
          hexInput.dispatchEvent(new Event('input'));
          data.hex = suggested[1];
          saveHex(method, colorId, data, hexInput, errorBox);
        };
        document.getElementById('bc-contrast-cancel').onclick = function () {
          contrastOverlay.hidden = true;
        };
      });
    }
    function linkPicker(picker, hex) {
      picker.addEventListener('input', function () { hex.value = picker.value; });
      hex.addEventListener('input', function () {
        if (/^#[0-9a-f]{6}$/i.test(hex.value)) picker.value = hex.value.toLowerCase();
      });
    }

    var customOverlay = document.getElementById('bc-custom-overlay');
    var customHex = document.getElementById('bc-custom-hex');
    var customError = document.getElementById('bc-custom-error');
    linkPicker(document.getElementById('bc-custom-picker'), customHex);
    document.getElementById('bc-add-custom').addEventListener('click', function () {
      customError.hidden = true;
      customOverlay.hidden = false;
    });
    document.getElementById('bc-custom-save').addEventListener('click', function () {
      saveHex('POST', '', {
        hex: customHex.value.trim(),
        label: document.getElementById('bc-custom-label').value,
        description: document.getElementById('bc-custom-description').value,
      }, customHex, customError);
    });

    // "Show more…" expander on the intro copy.
    var moreLink = document.getElementById('color-intro-more');
    var extra = document.getElementById('color-intro-extra');
    if (moreLink && extra) {
      moreLink.addEventListener('click', function (e) {
        e.preventDefault();
        var expanded = extra.hidden === false;
        extra.hidden = expanded;
        moreLink.textContent = expanded ? 'Show more...' : 'Show less';
      });
    }

    // Edit dialog: rename (up to 50 chars) and description; hex is fixed.
    var editOverlay = document.getElementById('bc-edit-overlay');
    var editLabel = document.getElementById('bc-edit-label');
    var editDesc = document.getElementById('bc-edit-description');
    var editError = document.getElementById('bc-edit-error');
    var editColorId = null;
    var editHexRow = document.getElementById('bc-edit-hex-row');
    var editHex = document.getElementById('bc-edit-hex');
    linkPicker(document.getElementById('bc-edit-picker'), editHex);
    function openEdit(colorId, label, description, hex) {
      editColorId = colorId;
      editLabel.value = label;
      editDesc.value = description;
      editHexRow.hidden = !hex;
      editHex.value = hex || '';
      editHex.dispatchEvent(new Event('input'));
      editError.hidden = true;
      editOverlay.hidden = false;
    }
    document.querySelectorAll('.bc-edit').forEach(function (btn) {
      btn.addEventListener('click', function () {
        openEdit(btn.getAttribute('data-color-id'),
          btn.getAttribute('data-label') || '',
          btn.getAttribute('data-description') || '',
          btn.getAttribute('data-hex'));
      });
    });
    document.getElementById('bc-edit-save').addEventListener('click', function () {
      if (!editColorId) return;
      if (editLabel.value.length > 50) {
        editError.textContent = 'Label must be 50 characters or fewer.';
        editError.hidden = false;
        return;
      }
      var data = { label: editLabel.value, description: editDesc.value };
      if (!editHexRow.hidden) data.hex = editHex.value.trim();
      saveHex('PATCH', editColorId, data, editHex, editError);
    });

    // Enable / Disable per row.
    document.querySelectorAll('.bc-disable').forEach(function (btn) {
      btn.addEventListener('click', function () {
        patchColor(btn.getAttribute('data-color-id'), { enabled: false }).then(function (ok) {
          if (ok) window.location.reload();
        });
      });
    });
    document.querySelectorAll('.bc-enable').forEach(function (btn) {
      btn.addEventListener('click', function () {
        patchColor(btn.getAttribute('data-color-id'), { enabled: true }).then(function (ok) {
          if (ok) window.location.reload();
        });
      });
    });

    // Drag-reorder enabled rows with SortableJS, which base.html loads deferred, so wire it
    // up on DOMContentLoaded.
    function initColorSort() {
      var list = document.getElementById('color-enabled-table');
      if (!list || !window.Sortable || Sortable.get(list.querySelector('tbody'))) return;
      new Sortable(list.querySelector('tbody'), {
        handle: '.color-drag',
        animation: 150,
        onEnd: function () {
          var rows = Array.prototype.slice.call(list.querySelectorAll('.color-admin-row'));
          var pending = [];
          rows.forEach(function (row, index) {
            var current = parseInt(row.getAttribute('data-sort-order'), 10);
            if (current !== index) {
              pending.push(patchColor(row.getAttribute('data-color-id'), { sort_order: index })
                .then(function (ok) { if (ok) row.setAttribute('data-sort-order', String(index)); }));
            }
          });
          Promise.all(pending).then(function () { /* order persisted; no reload needed */ });
        },
      });
    }
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', initColorSort);
    else initColorSort();

    // Cancel, × and Close use app.js's shared [data-close-dialog]
    // handler; this only opens the dialog and closes it on a backdrop click.
    function wireDialog(openId, overlayId) {
      var openBtn = document.getElementById(openId);
      var overlay = document.getElementById(overlayId);
      if (!openBtn || !overlay) return;
      openBtn.addEventListener('click', function () { overlay.hidden = false; });
      overlay.addEventListener('click', function (e) {
        if (e.target === overlay) overlay.hidden = true;
      });
    }
    wireDialog('bc-set-default', 'bc-default-overlay');
    wireDialog('bc-copy-from', 'bc-copy-overlay');

    // Set default color.
    document.querySelectorAll('.bc-default-pick').forEach(function (btn) {
      btn.addEventListener('click', function () {
        patchColor(btn.getAttribute('data-color-id'), { is_default: true }).then(function (ok) {
          if (ok) window.location.reload();
        });
      });
    });

    // Copy from board.
    var copyConfirm = document.getElementById('bc-copy-confirm');
    if (copyConfirm) {
      copyConfirm.addEventListener('click', function () {
        var copyError = document.getElementById('bc-copy-error');
        var picked = document.querySelector('input[name="copy-source"]:checked');
        if (!picked) {
          copyError.textContent = 'Pick a board to copy the palette from.';
          copyError.hidden = false;
          return;
        }
        copyError.hidden = true;
        fetch('/api/boards/' + encodeURIComponent(boardId) + '/colors/copy-from', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          credentials: 'same-origin',
          body: JSON.stringify({ source_board_id: picked.value }),
        }).then(function (res) {
          if (!res.ok) {
            copyError.textContent = 'Could not copy the palette.';
            copyError.hidden = false;
            return;
          }
          window.location.reload();
        });
      });
    }
  };

  pages['board-settings-new-task-position'] = function () {
    'use strict';
    var boardId = document.querySelector('.settings-page').getAttribute('data-board-id');
    var overlay = document.getElementById('ntp-overlay');
    document.getElementById('ntp-edit').addEventListener('click', function (e) {
      var dlg = overlay.querySelector('.dlg');
      var r = e.currentTarget.getBoundingClientRect();
      overlay.hidden = false;
      dlg.style.left = Math.max(8, Math.min(r.left, window.innerWidth - dlg.offsetWidth - 8)) + 'px';
      dlg.style.top = Math.max(8, Math.min(r.bottom + 4, window.innerHeight - dlg.offsetHeight - 8)) + 'px';
    });
    overlay.addEventListener('click', function (e) {
      if (e.target === overlay || e.target.closest('[data-ntp-close]')) overlay.hidden = true;
    });
    document.getElementById('ntp-save').addEventListener('click', function () {
      var top = overlay.querySelector('input[name="ntp"]:checked').value === 'top';
      document.getElementById('ntp-error').hidden = true;
      fetch('/api/boards/' + encodeURIComponent(boardId) + '/config', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ new_tasks_at_top: top }),
      }).then(function (res) {
        if (!res.ok) throw new Error('save failed');
        document.getElementById('ntp-value').textContent = top ? 'Top of column' : 'Bottom of column';
        overlay.hidden = true;
      }).catch(function () {
        var err = document.getElementById('ntp-error');
        err.textContent = 'Could not save the position of new tasks.';
        err.hidden = false;
      });
    });
  };

  function webhookRequest(method, url, body) {
    return fetch(url, {
      method: method,
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    }).then(function (res) {
      return res.text().then(function (text) {
        var data = null;
        try { data = text ? JSON.parse(text) : null; } catch (e) { data = null; }
        if (res.ok) return data;
        throw new Error((data && data.message) || text || ('HTTP ' + res.status));
      });
    });
  }

  function webhookProbeFailure(path, message) {
    if (message.indexOf('url must name a public host') !== 0) return message;
    return path === 'test-dns' ? 'Does not resolve to a public address' : 'could not connect';
  }

  function webhookProbeText(result) {
    if (result.error) return result.error;
    return 'Answered with HTTP ' + result.status;
  }

  function wireWebhookSecretDialog() {
    var overlay = document.getElementById('wh-secret-overlay');
    var value = document.getElementById('wh-secret-value');
    var copy = document.getElementById('wh-secret-copy');
    copy.addEventListener('click', function () {
      value.select();
      if (!navigator.clipboard) return;
      navigator.clipboard.writeText(value.value).then(function () { copy.textContent = 'Copied'; });
    });
    return function (secret) {
      value.value = secret;
      copy.textContent = 'Copy';
      document.getElementById('wh-secret-error').hidden = true;
      overlay.hidden = false;
      value.focus();
      value.select();
      return overlay;
    };
  }

  function tokenRequest(method, id, body) {
    var send = method === 'GET' || method === 'DELETE' ? fetch : window.pombPasskey.fetch;
    return send('/api/v1/auth/tokens/' + encodeURIComponent(id), {
      method: method,
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    }).then(function (res) {
      return res.text().then(function (text) {
        var data = null;
        try { data = text ? JSON.parse(text) : null; } catch (e) { data = null; }
        if (res.ok) return data;
        throw new Error((data && data.message) || text || ('HTTP ' + res.status));
      });
    });
  }

  function wireTokenRows() {
    if (!document.getElementById('token-table')) return;
    var errorBox = document.getElementById('tk-error');
    function fail(error) { errorBox.textContent = error.message; errorBox.hidden = false; }
    function overlay(id) { return document.getElementById(id); }
    var editError = document.getElementById('tk-edit-error');
    var editId = null;
    var deleteId = null;
    function describe(data) {
      document.getElementById('tk-show-expiry').textContent = data.expires_at
        ? 'Expires ' + new Date(data.expires_at * 1000).toISOString().slice(0, 10)
        : 'Never expires';
      document.getElementById('tk-show-boards').textContent = data.boards === TokenForm.boardsAll
        ? 'Boards: all'
        : 'Boards: ' + data.boards.map(function (board) { return board.name; }).join(', ');
      var list = document.getElementById('tk-show-permissions');
      list.textContent = '';
      data.permissions.forEach(function (name) {
        var item = document.createElement('li');
        item.textContent = name;
        list.appendChild(item);
      });
    }
    document.querySelectorAll('.token-row').forEach(function (row) {
      var id = row.dataset.tokenId;
      row.querySelector('.tk-show').addEventListener('click', function () {
        errorBox.hidden = true;
        tokenRequest('GET', id).then(function (data) {
          document.getElementById('tk-show-name').textContent = data.name;
          document.getElementById('tk-show-value').textContent = data.prefix + '…' + data.last4;
          describe(data);
          overlay('tk-show-overlay').hidden = false;
        }).catch(fail);
      });
      row.querySelector('.tk-edit').addEventListener('click', function () {
        errorBox.hidden = true;
        tokenRequest('GET', id).then(function (data) {
          editId = id;
          document.getElementById('tk-edit-name').value = data.name;
          editError.hidden = true;
          overlay('tk-edit-overlay').hidden = false;
          document.getElementById('tk-edit-name').focus();
        }).catch(fail);
      });
      row.querySelector('.tk-delete').addEventListener('click', function () {
        errorBox.hidden = true;
        deleteId = id;
        document.getElementById('tk-delete-name').textContent = row.dataset.name;
        overlay('tk-delete-overlay').hidden = false;
        document.getElementById('tk-delete-ok').focus();
      });
    });
    document.getElementById('tk-edit-form').addEventListener('submit', function (event) {
      event.preventDefault();
      editError.hidden = true;
      var name = document.getElementById('tk-edit-name').value.trim();
      if (!name) { editError.textContent = 'Give the token a name.'; editError.hidden = false; return; }
      tokenRequest('PATCH', editId, { name: name })
        .then(function () { window.location.reload(); })
        .catch(function (error) { editError.textContent = error.message; editError.hidden = false; });
    });
    document.getElementById('tk-delete-ok').addEventListener('click', function () {
      overlay('tk-delete-overlay').hidden = true;
      tokenRequest('DELETE', deleteId)
        .then(function () { window.location.reload(); })
        .catch(fail);
    });
  }

  pages['board-settings-webhooks'] = function () {
    wireTokenRows();
    var errorBox = document.getElementById('wh-error');
    function fail(error) { errorBox.textContent = error.message; errorBox.hidden = false; }
    var showSecret = wireWebhookSecretDialog();
    var openMenu = null;
    var deleteOverlay = document.getElementById('wh-delete-overlay');
    var deleteId = null;
    function closeMenu() {
      if (!openMenu) return;
      openMenu.menu.hidden = true;
      openMenu.button.setAttribute('aria-expanded', 'false');
      openMenu = null;
    }
    document.querySelectorAll('.webhook-row').forEach(function (row) {
      var id = row.dataset.webhookId;
      var menu = row.querySelector('.wh-menu');
      var button = row.querySelector('.wh-menu-btn');
      button.addEventListener('click', function (event) {
        event.stopPropagation();
        var wasOpen = openMenu && openMenu.menu === menu;
        closeMenu();
        if (wasOpen) return;
        var box = button.getBoundingClientRect();
        menu.style.top = box.bottom + 'px';
        menu.style.right = (window.innerWidth - box.right) + 'px';
        menu.hidden = false;
        button.setAttribute('aria-expanded', 'true');
        openMenu = { menu: menu, button: button };
      });
      row.querySelector('.wh-secret').addEventListener('click', function () {
        errorBox.hidden = true;
        webhookRequest('GET', '/api/webhooks/' + encodeURIComponent(id) + '/secret')
          .then(function (data) { showSecret(data.secret); })
          .catch(fail);
      });
      row.querySelector('.wh-toggle').addEventListener('click', function () {
        closeMenu();
        webhookRequest('PATCH', '/api/webhooks/' + encodeURIComponent(id), { enabled: row.dataset.enabled !== 'true' })
          .then(function () { window.location.reload(); })
          .catch(fail);
      });
      row.querySelector('.wh-delete').addEventListener('click', function () {
        closeMenu();
        deleteId = id;
        document.getElementById('wh-delete-name').textContent = row.dataset.name;
        deleteOverlay.hidden = false;
        document.getElementById('wh-delete-ok').focus();
      });
    });
    document.addEventListener('click', closeMenu);
    window.addEventListener('resize', closeMenu);
    window.addEventListener('scroll', closeMenu, true);
    document.getElementById('wh-delete-ok').addEventListener('click', function () {
      deleteOverlay.hidden = true;
      webhookRequest('DELETE', '/api/webhooks/' + encodeURIComponent(deleteId))
        .then(function () { window.location.reload(); })
        .catch(fail);
    });
  };

  pages['board-settings-inbound'] = () => {
    const errorBox = document.getElementById('ib-error');
    const fail = (error) => { errorBox.textContent = error.message; errorBox.hidden = false; };
    const overlay = document.getElementById('ib-address-overlay');
    const value = document.getElementById('ib-address-value');
    const copy = document.getElementById('ib-address-copy');
    const deleteOverlay = document.getElementById('ib-delete-overlay');
    let deleteId = null;
    const settingsOverlay = document.getElementById('ib-settings-overlay');
    const settingsColor = document.getElementById('ib-settings-color');
    const settingsLabels = document.getElementById('ib-settings-labels');
    const settingsSubtasks = document.getElementById('ib-settings-subtasks');
    const settingsSender = document.getElementById('ib-settings-sender');
    const settingsAllow = document.getElementById('ib-settings-allow');
    const settingsDeny = document.getElementById('ib-settings-deny');
    const settingsLineBreaks = document.getElementById('ib-settings-line-breaks');
    const settingsHtmlFirst = document.getElementById('ib-settings-html-first');
    const settingsLines = (box) => box.value.split(/\r?\n/).map((line) => line.trim()).filter((line) => line);
    let settingsId = null;
    copy.addEventListener('click', () => {
      value.select();
      if (!navigator.clipboard) return;
      navigator.clipboard.writeText(value.value).then(() => { copy.textContent = 'Copied'; });
    });
    overlay.addEventListener('click', (event) => {
      if (event.target.closest('[data-close-dialog]')) window.location.reload();
    });
    const showAddress = (issued) => {
      value.value = window.location.origin + issued.path;
      copy.textContent = 'Copy';
      overlay.hidden = false;
      value.focus();
      value.select();
    };
    const form = document.getElementById('ib-form');
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      errorBox.hidden = true;
      const body = {
        name: document.getElementById('ib-new-name').value,
        prefix: document.getElementById('ib-new-prefix').value.trim(),
        column_id: document.getElementById('ib-new-column').value,
      };
      webhookRequest('POST', `/api/boards/${encodeURIComponent(form.dataset.boardId)}/inbound-addresses`, body)
        .then(showAddress)
        .catch(fail);
    });
    document.querySelectorAll('.inbound-row').forEach((row) => {
      const id = row.dataset.inboundId;
      row.querySelector('.ib-rotate').addEventListener('click', () => {
        errorBox.hidden = true;
        webhookRequest('POST', `/api/inbound-addresses/${encodeURIComponent(id)}/rotate`)
          .then(showAddress)
          .catch(fail);
      });
      row.querySelector('.ib-delete').addEventListener('click', () => {
        deleteId = id;
        document.getElementById('ib-delete-name').textContent = row.dataset.name;
        deleteOverlay.hidden = false;
        document.getElementById('ib-delete-ok').focus();
      });
      row.querySelector('.ib-settings').addEventListener('click', () => {
        settingsId = id;
        document.getElementById('ib-settings-name').textContent = row.dataset.name;
        settingsColor.value = row.dataset.colorId;
        if (settingsColor.selectedIndex < 0) settingsColor.value = '';
        const labels = JSON.parse(row.dataset.labels);
        settingsLabels.querySelectorAll('option[data-stored]').forEach((option) => option.remove());
        labels.filter((label) => ![...settingsLabels.options].some((option) => option.value === label)).forEach((label) => {
          const option = new Option(label, label);
          option.dataset.stored = '';
          settingsLabels.add(option);
        });
        [...settingsLabels.options].forEach((option) => { option.selected = labels.includes(option.value); });
        settingsSubtasks.value = JSON.parse(row.dataset.subtasks).join('\n');
        settingsSender.checked = row.dataset.addSender === 'true';
        settingsAllow.value = JSON.parse(row.dataset.attachmentAllow).join('\n');
        settingsDeny.value = JSON.parse(row.dataset.attachmentDeny).join('\n');
        settingsLineBreaks.checked = row.dataset.htmlLineBreaks === 'true';
        settingsHtmlFirst.checked = row.dataset.htmlOverText === 'true';
        settingsOverlay.hidden = false;
        settingsColor.focus();
      });
    });
    document.getElementById('ib-settings-save').addEventListener('click', () => {
      settingsOverlay.hidden = true;
      errorBox.hidden = true;
      webhookRequest('PATCH', `/api/inbound-addresses/${encodeURIComponent(settingsId)}`, {
        color_id: settingsColor.value || null,
        labels: [...settingsLabels.selectedOptions].map((option) => option.value),
        subtasks: settingsLines(settingsSubtasks),
        add_sender: settingsSender.checked,
        attachment_allow: settingsLines(settingsAllow),
        attachment_deny: settingsLines(settingsDeny),
        html_line_breaks: settingsLineBreaks.checked,
        html_over_text: settingsHtmlFirst.checked,
      })
        .then(() => { window.location.reload(); })
        .catch(fail);
    });
    document.getElementById('ib-delete-ok').addEventListener('click', () => {
      deleteOverlay.hidden = true;
      webhookRequest('DELETE', `/api/inbound-addresses/${encodeURIComponent(deleteId)}`)
        .then(() => { window.location.reload(); })
        .catch(fail);
    });
  };

  pages['board-settings-webhook-form'] = function () {
    var form = document.getElementById('wh-form');
    var boardId = form.dataset.boardId;
    var webhookId = form.dataset.webhookId;
    var listUrl = '/b/' + encodeURIComponent(boardId) + '/settings/api-webhooks';
    var errorBox = document.getElementById('wh-form-error');
    var save = document.getElementById('wh-save');
    var showSecret = wireWebhookSecretDialog();

    var tabs = form.querySelectorAll('.wh-tab');
    function selectTab(name) {
      tabs.forEach(function (tab) {
        var on = tab.dataset.whTab === name;
        tab.setAttribute('aria-selected', on ? 'true' : 'false');
        tab.tabIndex = on ? 0 : -1;
        document.getElementById('wh-panel-' + tab.dataset.whTab).hidden = !on;
      });
    }
    tabs.forEach(function (tab) {
      tab.addEventListener('click', function () { selectTab(tab.dataset.whTab); });
    });

    function probe(button, result, path) {
      var url = document.getElementById('wh-url').value.trim();
      errorBox.hidden = true;
      result.textContent = 'Working...';
      button.disabled = true;
      webhookRequest('POST', '/api/boards/' + encodeURIComponent(boardId) + '/webhooks/' + path, { url: url })
        .then(function (data) { result.textContent = path === 'test-dns' ? data.message : webhookProbeText(data); })
        .catch(function (error) { result.textContent = webhookProbeFailure(path, error.message); })
        .then(function () { button.disabled = false; });
    }
    document.getElementById('wh-test-dns').addEventListener('click', function (event) {
      probe(event.target, document.getElementById('wh-dns-result'), 'test-dns');
    });
    document.getElementById('wh-test-request').addEventListener('click', function (event) {
      probe(event.target, document.getElementById('wh-test-result'), 'test-request');
    });

    document.getElementById('wh-secret-overlay').addEventListener('click', function (event) {
      if (event.target.closest('[data-close-dialog]')) window.location.assign(listUrl);
    });

    form.addEventListener('submit', function (event) {
      event.preventDefault();
      var body = {
        name: document.getElementById('wh-name').value,
        url: document.getElementById('wh-url').value.trim(),
        events: Array.prototype.map.call(form.querySelectorAll('input[name="event"]:checked'), function (box) { return box.value; }),
        column_id: document.getElementById('wh-column').value || null,
      };
      errorBox.hidden = true;
      save.disabled = true;
      var request = webhookId
        ? webhookRequest('PATCH', '/api/webhooks/' + encodeURIComponent(webhookId), body)
        : webhookRequest('POST', '/api/boards/' + encodeURIComponent(boardId) + '/webhooks', body);
      request.then(function (data) {
        if (webhookId) { window.location.assign(listUrl); return; }
        showSecret(data.secret);
      }).catch(function (error) {
        errorBox.textContent = error.message;
        errorBox.hidden = false;
        save.disabled = false;
      });
    });
  };

  pages['board-settings-rules'] = function () {
    'use strict';
    var boardId = document.querySelector('.settings-page').getAttribute('data-board-id');
    var form = document.getElementById('br-form');
    var errorBox = document.getElementById('br-error');
    var savedBox = document.getElementById('br-saved');
    function lines(text) {
      return text.split(/\r?\n/).map(function (s) { return s.trim(); }).filter(function (s) { return s; });
    }
    function count(input) {
      return input.value.trim() === '' ? null : Number(input.value);
    }
    const chosen = (select) => [...select.selectedOptions].map((option) => option.value);
    const labelMoves = () => [...form.querySelectorAll('.br-label-move')].map((row) => ({
      from: chosen(row.querySelector('.br-lm-from')),
      to: chosen(row.querySelector('.br-lm-to')),
      into_done: row.querySelector('.br-lm-done').checked,
      strip: lines(row.querySelector('.br-lm-strip').value),
    }));
    form.addEventListener('click', (event) => {
      const remove = event.target.closest('.br-lm-remove');
      if (remove) {
        remove.closest('.br-label-move').remove();
      } else if (event.target.closest('#br-lm-add')) {
        const blank = document.getElementById('br-lm-blank').content.firstElementChild;
        document.getElementById('br-lm-rows').appendChild(blank.cloneNode(true));
      }
    });
    let standard = false;
    document.getElementById('br-standard').addEventListener('click', () => {
      standard = true;
      form.requestSubmit();
    });
    const roleMoves = () => {
      const moves = {};
      form.querySelectorAll('.br-role').forEach((role) => {
        const byColumn = {};
        role.querySelectorAll('.br-move').forEach((row) => {
          if (!row.querySelector('.br-limit').checked) { return; }
          byColumn[row.dataset.fromId] = [...row.querySelectorAll('.br-target:checked')].map((input) => input.value);
        });
        if (Object.keys(byColumn).length) { moves[role.dataset.roleId] = byColumn; }
      });
      return moves;
    };
    const closedRoles = () => [...form.querySelectorAll('.br-role')]
      .filter((role) => role.querySelector('.br-closed').checked)
      .map((role) => role.dataset.roleId);
    form.addEventListener('submit', function (event) {
      event.preventDefault();
      errorBox.hidden = true;
      savedBox.hidden = true;
      const restore = standard;
      standard = false;
      var columns = {};
      form.querySelectorAll('.br-column').forEach(function (box) {
        columns[box.dataset.columnId] = {
          sections: lines(box.querySelector('.br-sections').value),
          outcomes_min: count(box.querySelector('.br-min')),
          outcomes_max: count(box.querySelector('.br-max')),
          outcomes_locked: box.querySelector('.br-outcomes-locked').checked,
          fields: Array.prototype.map.call(box.querySelectorAll('.br-field:checked'), function (input) { return input.value; }),
          forbidden_fields: Array.prototype.map.call(box.querySelectorAll('.br-forbidden-field:checked'), (input) => input.value),
        };
      });
      fetch('/api/boards/' + encodeURIComponent(boardId) + '/rules', {
        method: 'PUT',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
        body: JSON.stringify(restore
          ? { locked_labels: lines(document.getElementById('br-locked').value), columns: columns, label_moves: labelMoves() }
          : { locked_labels: lines(document.getElementById('br-locked').value), columns: columns, role_moves: roleMoves(), closed_roles: closedRoles(), label_moves: labelMoves() }),
      }).then(function (res) {
        if (res.ok) {
          if (restore) { window.location.reload(); return; }
          savedBox.hidden = false;
          return;
        }
        return res.text().then(function (text) {
          var message = text;
          try { message = JSON.parse(text).message || text; } catch (e) {}
          throw new Error(message || ('HTTP ' + res.status));
        });
      }).catch(function (error) {
        errorBox.textContent = error.message;
        errorBox.hidden = false;
      });
    });
  };

  pages['board-settings-labels'] = function () {
    'use strict';
    var section = document.getElementById('bl-section');
    var boardId = section.getAttribute('data-board-id');
    var body = document.getElementById('bl-rows');
    var errorBox = document.getElementById('bl-error');
    var savedBox = document.getElementById('bl-saved');
    var showAll = document.getElementById('bl-show-all');
    var palette = section.getAttribute('data-palette').split(',');
    function rows() {
      return Array.prototype.slice.call(body.querySelectorAll('.bl-row'));
    }
    var pending = Promise.resolve();
    function save() {
      pending = pending.then(send);
      return pending;
    }
    function send() {
      errorBox.hidden = true;
      savedBox.hidden = true;
      var highlights = [];
      var added = [];
      rows().forEach(function (row) {
        var label = row.dataset.label;
        if (row.querySelector('.bl-on').checked) {
          highlights.push({ label: label, color: row.querySelector('.bl-color').value });
        }
        if (row.dataset.cards === '0') added.push(label);
      });
      return fetch('/api/boards/' + encodeURIComponent(boardId) + '/label-settings', {
        method: 'PUT',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
        body: JSON.stringify({ highlights: highlights, show_all: showAll.checked, added: added }),
      }).then(function (res) {
        if (res.ok) { savedBox.hidden = false; return; }
        return res.text().then(function (text) {
          var message = text;
          try { message = JSON.parse(text).message || text; } catch (e) {}
          throw new Error(message || ('HTTP ' + res.status));
        });
      }).catch(function (error) {
        errorBox.textContent = error.message + ' Reload the page to start from the saved labels.';
        errorBox.hidden = false;
      });
    }
    function build(label) {
      var row = document.getElementById('bl-row-template').content.querySelector('.bl-row').cloneNode(true);
      row.dataset.label = label;
      row.dataset.cards = '0';
      row.querySelector('.bl-name').textContent = label;
      row.querySelector('.bl-on').setAttribute('aria-label', 'Highlight ' + label);
      var color = row.querySelector('.bl-color');
      color.value = palette[rows().length % palette.length];
      color.setAttribute('aria-label', label + ' color');
      row.querySelector('.bl-remove').setAttribute('aria-label', 'Remove ' + label);
      return row;
    }
    body.addEventListener('change', function (event) {
      var row = event.target.closest('.bl-row');
      if (!row) return;
      if (event.target.classList.contains('bl-on')) {
        row.querySelector('.bl-color').hidden = !event.target.checked;
      }
      save();
    });
    body.addEventListener('click', function (event) {
      var button = event.target.closest('.bl-remove');
      if (!button) return;
      button.closest('.bl-row').remove();
      save();
    });
    showAll.addEventListener('change', save);
    document.getElementById('bl-add').addEventListener('submit', function (event) {
      event.preventDefault();
      var input = document.getElementById('bl-add-name');
      var label = input.value.trim();
      if (!label) return;
      var known = rows().some(function (row) { return row.dataset.label === label; });
      if (!known) body.appendChild(build(label));
      input.value = '';
      save();
    });
  };

  pages['board-settings-groups'] = () => {
    'use strict';
    const section = document.getElementById('settings-limit-groups');
    const base = '/api/boards/' + encodeURIComponent(section.dataset.boardId) + '/limit-groups';
    const errorBox = document.getElementById('settings-group-error');
    const send = (method, url, body) => {
      errorBox.hidden = true;
      return fetch(url, {
        method,
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
        body: body ? JSON.stringify(body) : undefined,
      }).then((res) => {
        if (res.ok) { window.location.reload(); return undefined; }
        return res.text().then((text) => {
          let message = text;
          try { message = JSON.parse(text).message || text; } catch { message = text; }
          throw new Error(message || ('HTTP ' + res.status));
        });
      }).catch((error) => {
        errorBox.textContent = error.message;
        errorBox.hidden = false;
      });
    };
    document.getElementById('settings-group-form').addEventListener('submit', (event) => {
      event.preventDefault();
      const form = event.target;
      const ids = Array.from(form.querySelectorAll('input[name="column"]:checked'), (box) => box.value);
      send('POST', base, { column_ids: ids, limit: parseInt(form.elements.limit.value, 10) });
    });
    section.addEventListener('click', (event) => {
      const row = event.target.closest('tr[data-group-id]');
      if (!row) return;
      const url = base + '/' + encodeURIComponent(row.dataset.groupId);
      if (event.target.closest('[data-group-save]')) {
        const limit = parseInt(row.querySelector('.settings-group-limit').value, 10);
        if (!(limit >= 1)) {
          errorBox.textContent = 'The limit must be at least 1.';
          errorBox.hidden = false;
          return;
        }
        send('PATCH', url, { limit });
      } else if (event.target.closest('[data-group-unlink]')) {
        send('DELETE', url);
      }
    });
  };

  const WIDGET_TAB = Object.freeze({ PREVIEW: 'preview' });
  const WIDGET_TOOL = Object.freeze({ HELP: 'help' });
  const WIDGET_KIND = Object.freeze({ MARKDOWN: 'markdown', BOARD: 'board' });
  const TILE_SIZE = Object.freeze({
    rows: Object.freeze({ data: 'widgetRows', prefix: 'dashboard-tile-r' }),
    cols: Object.freeze({ data: 'widgetCols', prefix: 'dashboard-tile-c' }),
  });

  const refusalOf = (text, code) => {
    let message = text;
    try { message = JSON.parse(text).message || text; } catch (ignored) { message = text; }
    return message || `HTTP ${code}`;
  };

  const wireWidgetDialog = (menu, setMenu) => {
    const field = (id) => document.getElementById(id);
    const typeDialog = field('widget-type-dialog');
    const widgetDialog = field('widget-dialog');
    const widgetsUrl = (widgetId) => {
      const base = `/api/dashboards/${encodeURIComponent(field('dashboard-page').dataset.dashboardId)}/widgets`;
      return widgetId ? `${base}/${encodeURIComponent(widgetId)}` : base;
    };
    let editing = '';
    let previewSeq = 0;

    const renderPreview = () => {
      const shown = field('widget-preview');
      const text = field('widget-text').value;
      const seq = ++previewSeq;
      if (!text.trim()) {
        shown.textContent = 'Nothing to preview';
        return;
      }
      shown.textContent = '';
      fetch('/api/markdown/preview', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ description: text }),
      })
        .then((res) => (res.ok ? res.text() : Promise.reject(res.status)))
        .then((html) => {
          if (seq === previewSeq) shown.innerHTML = html;
        })
        .catch((status) => {
          if (seq !== previewSeq) return;
          shown.textContent = status === 400 ? 'The text is too long to preview' : 'The preview could not be loaded';
        });
    };
    const showTab = (preview) => {
      field('widget-tab-write').setAttribute('aria-selected', preview ? 'false' : 'true');
      field('widget-tab-preview').setAttribute('aria-selected', preview ? 'true' : 'false');
      field('widget-text').hidden = preview;
      field('widget-tools').hidden = preview;
      field('widget-help').hidden = true;
      field('widget-preview').hidden = !preview;
      if (preview) renderPreview();
    };
    const openForm = (widget) => {
      editing = widget.id;
      field('widget-dialog-title').textContent = widget.id ? 'Edit markdown widget' : 'Add markdown widget';
      field('widget-name').value = widget.name;
      field('widget-text').value = widget.text;
      field('widget-rows').value = String(widget.rows);
      field('widget-cols').value = String(widget.cols);
      field('widget-error').hidden = true;
      showTab(false);
      widgetDialog.hidden = false;
      field('widget-name').focus();
    };

    const closeForm = () => {
      widgetDialog.hidden = true;
      editing = '';
      field('widget-name').value = '';
      field('widget-text').value = '';
      field('widget-error').hidden = true;
      showTab(false);
      field('widget-save').disabled = false;
    };

    const askKind = (event) => {
      if (!event.target.closest('[data-dash-act="add-widget"]')) return;
      setMenu(false);
      typeDialog.hidden = false;
    };
    menu.addEventListener('click', askKind);
    field('dashboard-edit-bar').addEventListener('click', askKind);
    typeDialog.addEventListener('click', (event) => {
      if (!event.target.closest('[data-widget-kind="markdown"]')) return;
      typeDialog.hidden = true;
      openForm({ id: '', name: '', text: '', rows: 2, cols: 2 });
    });
    field('dashboard-grid').addEventListener('click', (event) => {
      if (!event.target.closest('[data-dash-act="edit-widget"]')) return;
      const tile = event.target.closest('[data-widget-id]').dataset;
      openForm({
        id: tile.widgetId,
        name: tile.widgetName,
        text: tile.widgetText,
        rows: tile.widgetRows,
        cols: tile.widgetCols,
      });
    });
    widgetDialog.addEventListener('click', (event) => {
      const tab = event.target.closest('[data-widget-tab]');
      if (tab) showTab(tab.dataset.widgetTab === WIDGET_TAB.PREVIEW);
    });
    field('widget-tools').addEventListener('click', (event) => {
      const tool = event.target.closest('[data-widget-tool]');
      if (!tool) return;
      if (tool.dataset.widgetTool === WIDGET_TOOL.HELP) {
        field('widget-help').hidden = !field('widget-help').hidden;
        return;
      }
      const input = field('widget-text');
      const next = markdownToolbarEdit(input.value, input.selectionStart, input.selectionEnd, tool.dataset.widgetTool);
      input.value = next.value;
      input.focus();
      input.setSelectionRange(next.start, next.end);
    });
    field('widget-form').addEventListener('submit', (event) => {
      event.preventDefault();
      const adding = !editing;
      const body = {
        name: field('widget-name').value,
        rows: Number(field('widget-rows').value),
        cols: Number(field('widget-cols').value),
        text: field('widget-text').value,
      };
      if (adding) body.kind = WIDGET_KIND.MARKDOWN;
      field('widget-save').disabled = true;
      fetch(widgetsUrl(editing), {
        method: adding ? 'POST' : 'PATCH',
        headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
        body: JSON.stringify(body),
      }).then((res) => {
        if (!res.ok) return res.text().then((text) => { throw new Error(refusalOf(text, res.status)); });
        return adding ? res.json().then((widget) => widget.id) : editing;
      }).then((widgetId) => window.DashboardTiles.place(widgetId)).then(closeForm).catch((ex) => {
        field('widget-error').textContent = `Could not save the widget: ${ex.message}`;
        field('widget-error').hidden = false;
        field('widget-save').disabled = false;
      });
    });
  };

  const dashboardSend = (url, method, body) => fetch(url, {
    method,
    headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
    body: JSON.stringify(body),
  }).then((res) => {
    if (res.ok) return res;
    return res.text().then((text) => { throw new Error(refusalOf(text, res.status)); });
  });

  const dashboardTileSizesShow = (tile) => {
    Object.keys(TILE_SIZE).forEach((name) => {
      tile.querySelector(`[data-dash-size="${name}"]`).value = tile.dataset[TILE_SIZE[name].data];
    });
  };

  const dashboardWidgetResize = (select, widgetUrl, showError) => {
    const tile = select.closest('[data-widget-id]');
    const axis = TILE_SIZE[select.dataset.dashSize];
    const size = Number(select.value);
    dashboardSend(widgetUrl, 'PATCH', { [select.dataset.dashSize]: size }).then(() => {
      tile.dataset[axis.data] = String(size);
      tile.className = tile.className.split(' ')
        .filter((name) => !name.startsWith(axis.prefix))
        .concat(axis.prefix + size)
        .join(' ');
    }).catch((ex) => {
      select.value = tile.dataset[axis.data];
      showError(`Could not resize the widget: ${ex.message}`);
    });
  };

  const dashboardWidgetRemove = (tile, widgetUrl, showError) => {
    confirmThen('Remove widget',
      `Remove the widget "${tile.dataset.widgetName}"? This cannot be undone.`,
      'Remove', () => {
        fetch(widgetUrl, { method: 'DELETE', headers: { Accept: 'application/json' } }).then((res) => {
          if (res.ok) {
            window.DashboardTiles.drop(tile);
            return;
          }
          return res.text().then((text) => { throw new Error(refusalOf(text, res.status)); });
        }).catch((ex) => showError(`Could not remove the widget: ${ex.message}`));
      });
  };

  const wireDashboardLayout = (bar) => {
    const page = document.getElementById('dashboard-page');
    const grid = document.getElementById('dashboard-grid');
    const errorBox = document.getElementById('dashboard-layout-error');
    const dashboardUrl = () => `/api/dashboards/${encodeURIComponent(page.dataset.dashboardId)}`;
    const tiles = () => Array.from(grid.querySelectorAll('[data-widget-id]'));
    const tileIds = () => tiles().map((tile) => tile.dataset.widgetId);
    const showError = (message) => {
      errorBox.textContent = message;
      errorBox.hidden = false;
    };
    const widgetUrl = (tile) => `${dashboardUrl()}/widgets/${encodeURIComponent(tile.dataset.widgetId)}`;
    const emptyNote = document.getElementById('dashboard-empty');
    let saved = tileIds();
    let saving = false;
    let sortable = null;

    const showEmptyNote = () => {
      emptyNote.hidden = tiles().length > 0;
    };
    const tileFrom = (html) => {
      const holder = document.createElement('template');
      holder.innerHTML = html;
      return holder.content.firstElementChild;
    };
    const place = (widgetId) => fetch(`${dashboardUrl()}/widgets/${encodeURIComponent(widgetId)}/tile`, {
      headers: { Accept: 'text/html' },
    }).then((res) => (res.ok ? res.text() : Promise.reject(new Error(`HTTP ${res.status}`)))).then((html) => {
      const fresh = tileFrom(html);
      const old = tiles().find((tile) => tile.dataset.widgetId === widgetId);
      if (old) old.replaceWith(fresh);
      else grid.appendChild(fresh);
      dashboardTileSizesShow(fresh);
      if (fresh.dataset.widgetKind === WIDGET_KIND.BOARD && window.DashboardBoardWidget) window.DashboardBoardWidget.draw(fresh);
      if (!saved.includes(widgetId)) saved = saved.concat(widgetId);
      showEmptyNote();
    }).catch(() => { window.location.reload(); });
    const drop = (tile) => {
      saved = saved.filter((id) => id !== tile.dataset.widgetId);
      tile.remove();
      showEmptyNote();
    };
    window.DashboardTiles = { place, drop };

    const syncSortable = () => {
      if (sortable) sortable.option('disabled', bar.hidden || saving);
    };
    const restoreOrder = () => {
      const byId = new Map(tiles().map((tile) => [tile.dataset.widgetId, tile]));
      saved.forEach((id) => grid.appendChild(byId.get(id)));
    };
    const keptOrder = (order) => {
      const held = tileIds();
      return order.filter((id) => held.includes(id)).concat(held.filter((id) => !order.includes(id)));
    };
    const saveOrder = () => {
      const order = tileIds();
      if (order.join() === saved.join()) return;
      errorBox.hidden = true;
      saving = true;
      syncSortable();
      dashboardSend(`${dashboardUrl()}/layout`, 'PUT', { order }).then(() => {
        saved = keptOrder(order);
      }).catch((ex) => {
        restoreOrder();
        showError(`Could not save the order: ${ex.message}`);
      }).then(() => {
        saving = false;
        syncSortable();
      });
    };

    const initSortable = () => {
      if (sortable || !window.Sortable) return;
      sortable = new window.Sortable(grid, {
        handle: '[data-dash-handle]',
        filter: 'button, select',
        preventOnFilter: false,
        animation: 150,
        disabled: bar.hidden,
        onEnd: saveOrder,
      });
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', initSortable);
    else initSortable();

    tiles().forEach(dashboardTileSizesShow);
    grid.addEventListener('change', (event) => {
      if (!event.target.closest('[data-dash-size]')) return;
      errorBox.hidden = true;
      dashboardWidgetResize(event.target, widgetUrl(event.target.closest('[data-widget-id]')), showError);
    });
    grid.addEventListener('click', (event) => {
      if (!event.target.closest('[data-dash-act="remove-widget"]')) return;
      errorBox.hidden = true;
      const tile = event.target.closest('[data-widget-id]');
      dashboardWidgetRemove(tile, widgetUrl(tile), showError);
    });

    return (editing) => {
      bar.hidden = !editing;
      page.classList.toggle('dashboard-editing', editing);
      errorBox.hidden = true;
      syncSortable();
    };
  };

  pages['dashboard'] = () => {
    const gear = document.getElementById('dashboard-gear-btn');
    const menu = document.getElementById('dashboard-gear-menu');
    const setEditing = wireDashboardLayout(document.getElementById('dashboard-edit-bar'));
    const setMenu = (open) => {
      menu.hidden = !open;
      gear.setAttribute('aria-expanded', open ? 'true' : 'false');
    };
    gear.addEventListener('click', (event) => {
      event.stopPropagation();
      setMenu(menu.hidden);
    });
    document.addEventListener('click', () => setMenu(false));
    document.getElementById('dashboard-edit-layout').addEventListener('click', () => {
      setMenu(false);
      setEditing(true);
    });
    document.getElementById('dashboard-edit-done').addEventListener('click', () => {
      setEditing(false);
    });
    wireWidgetDialog(menu, setMenu);
  };

  pages['dashboard-settings'] = () => {
    const section = document.getElementById('dashboard-settings');
    const url = `/api/dashboards/${encodeURIComponent(section.dataset.dashboardId)}`;
    const status = document.getElementById('dashboard-status');
    const error = document.getElementById('dashboard-error');
    const deleteButton = document.getElementById('dashboard-delete');
    const request = (method, body) => {
      status.hidden = true;
      error.hidden = true;
      return fetch(url, {
        method,
        headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
        body: body === undefined ? undefined : JSON.stringify(body),
      }).then((res) => {
        if (res.ok) return res;
        return res.text().then((text) => { throw new Error(refusalOf(text, res.status)); });
      });
    };
    const fail = (prefix) => (ex) => {
      error.textContent = prefix + ex.message;
      error.hidden = false;
      deleteButton.disabled = false;
    };
    document.getElementById('dashboard-name-form').addEventListener('submit', (event) => {
      event.preventDefault();
      request('PATCH', { name: event.target.elements.name.value })
        .then((res) => res.json())
        .then((data) => {
          section.dataset.dashboardName = data.name;
          document.getElementById('dashboard-name').value = data.name;
          status.textContent = 'Saved.';
          status.hidden = false;
        })
        .catch(fail('Could not rename the dashboard: '));
    });
    deleteButton.addEventListener('click', () => {
      confirmThen('Delete dashboard',
        `Delete the dashboard "${section.dataset.dashboardName}"? This cannot be undone.`,
        'Delete', () => {
          deleteButton.disabled = true;
          request('DELETE').then(() => {
            window.location.href = '/boards/new';
          }).catch(fail('Could not delete the dashboard: '));
        });
    });
  };

  document.querySelectorAll('[data-page]').forEach(function (marker) {
    var page = pages[marker.dataset.page];
    if (typeof page !== 'function') {
      console.error('Unknown data-page: ' + marker.dataset.page);
      return;
    }
    try {
      page();
    } catch (error) {
      console.error('data-page ' + marker.dataset.page + ' failed: ', error);
    }
  });

  document.addEventListener('DOMContentLoaded', function () {
    document.querySelectorAll('[data-page-init]').forEach(function (marker) {
      var page = window[marker.dataset.pageInit];
      if (!page || typeof page.init !== 'function') {
        console.error('Unknown data-page-init: ' + marker.dataset.pageInit);
        return;
      }
      var args = [marker.dataset.boardId, marker.dataset.doneColumnId].filter(function (value) {
        return value !== undefined;
      });
      page.init.apply(page, args);
    });
  });
})();
