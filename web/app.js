const ui = {
  empty: document.querySelector('#empty-view'),
  review: document.querySelector('#review-view'),
  complete: document.querySelector('#complete-view'),
  chooseFiles: document.querySelector('#choose-files'),
  stage: document.querySelector('#file-stage'),
  details: document.querySelector('#file-details'),
  progressCopy: document.querySelector('#progress-copy'),
  progressBar: document.querySelector('#progress-bar'),
  markedCount: document.querySelector('#marked-count'),
  trashCount: document.querySelector('#trash-count'),
  completeTrashCount: document.querySelector('#complete-trash-count'),
  markedDialog: document.querySelector('#marked-dialog'),
  finalizeDialog: document.querySelector('#finalize-dialog'),
  markedList: document.querySelector('#marked-list'),
  trashDialog: document.querySelector('#trash-dialog'),
  trashList: document.querySelector('#trash-list'),
  storageDialog: document.querySelector('#storage-dialog'),
  clearDialog: document.querySelector('#clear-dialog'),
  cooldownBanner: document.querySelector('#cooldown-banner'),
  cooldownSeconds: document.querySelector('#cooldown-seconds'),
  pauseBanner: document.querySelector('#pause-banner'),
  importStatus: document.querySelector('#import-status'),
  importCopy: document.querySelector('#import-copy'),
  cancelImport: document.querySelector('#cancel-import'),
  undo: document.querySelector('#undo-button'),
  completeUndo: document.querySelector('#complete-undo'),
  keep: document.querySelector('#keep-button'),
  mark: document.querySelector('#mark-button'),
  pause: document.querySelector('#pause-button'),
};

const appState = {
  session: null,
  paused: false,
  cooldown: false,
  canUndo: false,
  decisionInFlight: false,
  permanentDeleteInFlight: false,
  actions: [],
  importController: null,
  pickerInFlight: false,
  selectedMarkedIds: new Set(),
  markedItems: new Map(),
  touchStart: null,
};

async function requestJson(url, options = {}) {
  const response = await fetch(url, { credentials: 'same-origin', ...options });
  let payload = {};

  try {
    payload = await response.json();
  } catch (_) {
    /* An empty server response is handled below. */
  }

  if (!response.ok) {
    throw new Error(payload.message || 'Baleen could not complete that action.');
  }

  return payload;
}

function formatBytes(bytes) {
  if (!bytes) return '0 bytes';

  const units = ['bytes', 'KB', 'MB', 'GB'];
  let size = bytes;
  let unit = 0;

  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }

  return `${size >= 10 || unit === 0 ? Math.round(size) : size.toFixed(1)} ${units[unit]}`;
}

function setVisible(element, visible) {
  element.hidden = !visible;
}

function showError(error) {
  const message = error instanceof Error ? error.message : 'Something went wrong.';
  window.alert(message);
}

function buildElement(tagName, className, text) {
  const element = document.createElement(tagName);

  if (className) element.className = className;
  if (text !== undefined) element.textContent = text;

  return element;
}

function updateScreen() {
  const session = appState.session;

  if (!session) return;

  ui.markedCount.textContent = String(session.marked.length);
  ui.trashCount.textContent = String(session.trash.length);
  ui.completeTrashCount.textContent = String(session.trash.length);

  setVisible(document.querySelector('#complete-marked'), session.marked.length > 0);
  setVisible(document.querySelector('#trash-open'), session.trash.length > 0);
  setVisible(document.querySelector('#complete-trash'), session.trash.length > 0);

  const usesSystemTrash = session.trash_mode === 'system';

  document.querySelector('#trash-open').firstChild.textContent = usesSystemTrash
    ? 'Recycle Bin '
    : 'Baleen Trash ';

  document.querySelector('#complete-trash-label').textContent = usesSystemTrash
    ? 'Open Recycle Bin'
    : 'Baleen Trash';

  document.querySelector('#trash-heading').textContent = usesSystemTrash
    ? 'Baleen copies in Recycle Bin'
    : 'Baleen Trash';

  document.querySelector('#trash-description').textContent = usesSystemTrash
    ? 'Baleen sends only its own copies to the Windows Recycle Bin. Restore a copy here to return it to Baleen. Your source files were never moved.'
    : 'This is Baleen’s in-app Trash, separate from the computer’s Trash. Restore an item to put it back in your review list.';

  document.querySelector('#marked-instruction').textContent =
    'Review every marked item. Select up to 100 linked originals per deletion batch. Older or unlinked items stay untouched.';

  document.querySelector('#clear-description').textContent = usesSystemTrash
    ? 'This permanently removes Baleen’s stored copies and only Baleen copies in the Windows Recycle Bin. It clears local source paths and fingerprints, but will not empty the bin or remove originals. This cannot be undone.'
    : 'This permanently removes Baleen’s copies and local source paths and fingerprints, and clears your review list. It does not remove originals. This cannot be undone.';

  document.querySelector('#storage-description').textContent =
    'Baleen’s copies and local SQLite index live in this folder. The index stores paths and fingerprints only for files selected through Baleen’s native picker. Permanent deletion requires review and a separate typed confirmation.';

  document.querySelector('#storage-summary').textContent = usesSystemTrash
    ? `${formatBytes(session.used_bytes)} tracked in Baleen and the Windows Recycle Bin.`
    : `${formatBytes(session.used_bytes)} stored in Baleen’s local copies.`;

  document.querySelector('#storage-used').textContent = formatBytes(session.used_bytes);
  document.querySelector('#storage-location').textContent = session.data_location;

  ui.undo.disabled =
    !appState.canUndo ||
    appState.paused ||
    appState.cooldown ||
    appState.decisionInFlight;

  setVisible(ui.completeUndo, appState.canUndo && !session.current);

  ui.completeUndo.disabled =
    appState.paused ||
    appState.cooldown ||
    appState.decisionInFlight;

  ui.keep.disabled =
    appState.paused ||
    appState.cooldown ||
    appState.decisionInFlight;

  ui.mark.disabled =
    appState.paused ||
    appState.cooldown ||
    appState.decisionInFlight;

  ui.pause.textContent = appState.paused ? '▶  Resume review' : 'Ⅱ  Pause review';

  setVisible(ui.pauseBanner, appState.paused);
  setVisible(ui.empty, session.total === 0);
  setVisible(ui.review, session.total > 0 && Boolean(session.current));
  setVisible(ui.complete, session.total > 0 && !session.current);

  if (session.total > 0) {
    const percent = Math.min(100, Math.round((session.done / session.total) * 100));
    ui.progressBar.value = percent;
  } else {
    ui.progressBar.value = 0;
  }

  if (session.current) {
    renderCurrent(session.current);
  } else {
    const completeNotes = [];

    if (session.marked.length) {
      completeNotes.push(
        `${session.marked.length} item${session.marked.length === 1 ? ' is' : 's are'} still in your marked list. Review its status before taking a final action.`,
      );
    }

    const retainedCount =
      session.total -
      session.items.length -
      session.marked.length -
      session.trash.length;

    if (retainedCount > 0) {
      completeNotes.push(
        `${retainedCount} item${retainedCount === 1 ? ' is' : 's are'} kept in Baleen.`,
      );
    }

    const systemTrashCount = session.trash.filter(
      item => item.trash_location === 'system',
    ).length;

    const appTrashCount = session.trash.length - systemTrashCount;

    if (systemTrashCount) {
      completeNotes.push(
        `${systemTrashCount} Baleen ${systemTrashCount === 1 ? 'copy is' : 'copies are'} in the Windows Recycle Bin.`,
      );
    }

    if (appTrashCount) {
      completeNotes.push(
        `${appTrashCount} Baleen ${appTrashCount === 1 ? 'copy is' : 'copies are'} in Baleen Trash.`,
      );
    }

    if (session.trash.length) {
      completeNotes.push('Your original files are unchanged.');
    }

    if (!completeNotes.length) {
      completeNotes.push(
        'Nothing is currently stored in Baleen. You can add another batch whenever you like.',
      );
    }

    document.querySelector('#complete-summary').textContent = completeNotes.join(' ');
  }
}

function renderCurrent(item) {
  ui.progressCopy.textContent =
    `Item ${Math.min(appState.session.done + 1, appState.session.total)} of ${appState.session.total}`;

  ui.stage.replaceChildren();
  ui.details.replaceChildren();

  if (item.previewable) {
    const image = document.createElement('img');

    image.className = 'image-preview';
    image.alt = `Preview of ${item.name}`;
    image.src = `/api/files/${encodeURIComponent(item.id)}/preview`;
    image.draggable = false;

    ui.stage.append(image);
  } else if (item.kind === 'PDF document') {
    const sheet = buildElement('div', 'paper-sheet');

    sheet.append(
      buildElement('div', 'paper-topline', `SAFE DOCUMENT CARD · ${item.extension || 'PDF'}`),
    );
    sheet.append(buildElement('h2', 'paper-title', item.name));
    sheet.append(
      buildElement('p', 'paper-subtitle', 'PDF document · content is not opened in Baleen'),
    );
    sheet.append(buildElement('div', 'paper-rule'));
    sheet.append(buildElement('div', 'paper-rule medium'));
    sheet.append(buildElement('div', 'paper-rule short'));
    sheet.append(
      buildElement('div', 'paper-content', 'STATIC FILE CARD · NO ACTIVE CONTENT'),
    );
    sheet.append(buildElement('div', 'paper-rule'));
    sheet.append(buildElement('div', 'paper-rule medium'));
    sheet.append(buildElement('span', 'paper-stamp', 'LOCAL COPY'));

    ui.stage.append(sheet);
  } else {
    const card = buildElement('div', 'generic-file');
    const extension = item.extension
      ? item.extension.slice(0, 6).toUpperCase()
      : 'FILE';

    card.append(buildElement('div', 'file-mark', extension));
    card.append(buildElement('p', '', 'Safe file card'));
    card.append(
      buildElement('p', '', 'Baleen does not execute or interpret this file type.'),
    );

    ui.stage.append(card);
  }

  ui.details.append(buildElement('span', 'file-type', item.kind));
  ui.details.append(buildElement('h2', '', item.name));

  ui.details.append(
    buildElement(
      'p',
      'file-subtitle',
      item.extension ? `.${item.extension} file · Baleen copy` : 'File · Baleen copy',
    ),
  );

  const infoRows = [
    ['Type', item.kind],
    ['File size', formatBytes(item.bytes)],
    [
      'Original file',
      item.original_deleted ? 'Already removed; Baleen cleanup pending' : 'Left unchanged',
    ],
  ];

  infoRows.forEach(([label, value]) => {
    const row = buildElement('div', 'detail-row');

    row.append(
      buildElement('span', '', label),
      buildElement('span', '', value),
    );

    ui.details.append(row);
  });

  const note = buildElement(
    'p',
    'safe-note',
    item.previewable
      ? 'Photo preview from Baleen’s local copy. Marking it only adds it to your review list.'
      : 'This file stays in Baleen’s local copy. Use the download action only if you choose to open it yourself.',
  );

  ui.details.append(note);

  const download = document.createElement('a');

  download.className = 'open-copy';
  download.href = `/api/files/${encodeURIComponent(item.id)}/download`;
  download.textContent = 'Download Baleen copy';
  download.setAttribute('download', '');

  ui.details.append(download);
}

async function refreshSession() {
  appState.session = await requestJson('/api/session');
  updateScreen();
}

async function decide(decision) {
  if (appState.paused || appState.cooldown || !appState.session?.current) return;

  const now = Date.now();

  appState.actions = appState.actions.filter(time => now - time < 2000);

  if (appState.actions.length >= 4) {
    startCooldown();
    return;
  }

  appState.actions.push(now);

  if (appState.decisionInFlight) return;

  const currentId = appState.session.current.id;

  appState.decisionInFlight = true;
  updateScreen();

  try {
    await requestJson(`/api/files/${encodeURIComponent(currentId)}/decision`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ decision }),
    });

    appState.canUndo = true;
    appState.session = await requestJson('/api/session');
    updateScreen();
  } catch (error) {
    if (error.message.includes('wait a moment')) {
      startCooldown();
    } else {
      showError(error);
    }
  } finally {
    appState.decisionInFlight = false;
    updateScreen();
  }
}

function startCooldown() {
  if (appState.cooldown) return;

  appState.cooldown = true;
  appState.paused = true;

  let secondsLeft = 3;

  ui.cooldownSeconds.textContent = String(secondsLeft);
  setVisible(ui.cooldownBanner, true);
  updateScreen();

  const timer = window.setInterval(() => {
    secondsLeft -= 1;
    ui.cooldownSeconds.textContent = String(Math.max(secondsLeft, 0));

    if (secondsLeft <= 0) {
      window.clearInterval(timer);
      appState.cooldown = false;
      appState.paused = false;
      appState.actions = [];
      setVisible(ui.cooldownBanner, false);
      updateScreen();
    }
  }, 1000);
}

async function undoDecision() {
  if (
    !appState.canUndo ||
    appState.paused ||
    appState.cooldown ||
    appState.decisionInFlight
  ) {
    return;
  }

  try {
    appState.session = await requestJson('/api/undo', { method: 'POST' });
    appState.canUndo = false;
    updateScreen();
  } catch (error) {
    showError(error);
  }
}

async function importFiles(selection) {
  if (!selection?.token || !selection.files?.length || appState.importController) {
    return;
  }

  const controller = { cancelRequested: false };

  appState.importController = controller;
  setVisible(ui.importStatus, true);
  ui.chooseFiles.disabled = true;
  ui.cancelImport.hidden = false;
  ui.cancelImport.disabled = false;
  ui.cancelImport.textContent = 'Cancel import';
  document.querySelector('#import-more').disabled = true;

  let imported = 0;

  try {
    for (let index = 0; index < selection.files.length; index += 1) {
      if (controller.cancelRequested) break;

      const selectedFile = selection.files[index];

      ui.importCopy.textContent =
        `Importing ${imported + 1} of ${selection.files.length}: ${selectedFile.name}`;

      await requestJson(
        `/api/import/${encodeURIComponent(selection.token)}/file/${index}`,
        { method: 'POST' },
      );

      imported += 1;

      if (controller.cancelRequested) break;
    }
  } catch (error) {
    showError(error);
  } finally {
    if (imported < selection.files.length) {
      try {
        await requestJson(
          `/api/import/${encodeURIComponent(selection.token)}/cancel`,
          { method: 'POST' },
        );
      } catch (_) {
        /* The current file may have completed; refresh below reports actual imports. */
      }
    }

    appState.importController = null;
    setVisible(ui.importStatus, false);
    ui.chooseFiles.disabled = false;
    ui.cancelImport.disabled = false;
    ui.cancelImport.hidden = false;
    document.querySelector('#import-more').disabled = false;

    await refreshSession();

    if (imported < selection.files.length && imported) {
      ui.importCopy.textContent =
        `${imported} file${imported === 1 ? '' : 's'} imported; the remaining selection was cancelled.`;
    }
  }
}

function addListEmpty(container, message) {
  container.append(buildElement('p', 'list-empty', message));
}

function renderMarkedDialog() {
  ui.markedList.replaceChildren();
  appState.selectedMarkedIds = new Set();

  appState.markedItems = new Map(
    appState.session.marked.map(item => [item.id, item]),
  );

  if (!appState.session.marked.length) {
    addListEmpty(ui.markedList, 'No items are marked for removal.');
  }

  appState.session.marked.forEach(item => {
    const row = buildElement('label', 'list-row');
    const checkbox = document.createElement('input');

    checkbox.type = 'checkbox';

    const canDelete = item.source_deletable || item.original_deleted;

    checkbox.disabled = !canDelete;

    checkbox.addEventListener('change', () => {
      if (checkbox.checked) {
        appState.selectedMarkedIds.add(item.id);
      } else {
        appState.selectedMarkedIds.delete(item.id);
      }

      const selectionAtLimit = appState.selectedMarkedIds.size >= 100;

      ui.markedList.querySelectorAll('input[type="checkbox"]').forEach(input => {
        if (
          !input.checked &&
          input.closest('.list-row')
            ?.querySelector('.list-meta')
            ?.textContent.includes('No source link')
        ) {
          return;
        }

        input.disabled = !input.checked && selectionAtLimit;
      });

      document.querySelector('#move-trash').disabled =
        appState.selectedMarkedIds.size === 0;
    });

    const name = buildElement('span', 'list-name', item.name);

    const status = canDelete
      ? (
          item.original_deleted
            ? 'Original deleted · finish Baleen cleanup'
            : 'Original linked'
        )
      : 'No source link · re-import through Baleen';

    const meta = buildElement(
      'span',
      'list-meta',
      `${item.kind} · ${formatBytes(item.bytes)} · ${status}`,
    );

    row.append(checkbox, name, meta);
    ui.markedList.append(row);
  });

  document.querySelector('#move-trash').disabled =
    appState.selectedMarkedIds.size === 0;
}

function renderTrashDialog() {
  ui.trashList.replaceChildren();

  if (!appState.session.trash.length) {
    addListEmpty(ui.trashList, 'Baleen Trash is empty.');
  }

  appState.session.trash.forEach(item => {
    const row = buildElement('div', 'list-row');

    row.append(
      buildElement(
        'span',
        'file-type',
        item.trash_location === 'system' ? 'Recycle Bin' : 'Baleen Trash',
      ),
    );

    row.append(buildElement('span', 'list-name', item.name));

    const restore = buildElement('button', 'footer-link', 'Restore');

    restore.type = 'button';

    restore.addEventListener('click', async () => {
      try {
        await requestJson(
          `/api/trash/${encodeURIComponent(item.id)}/restore`,
          { method: 'POST' },
        );

        await refreshSession();
        renderTrashDialog();
      } catch (error) {
        showError(error);
      }
    });

    row.append(restore);
    ui.trashList.append(row);
  });
}

async function openDialog(dialog, refresh = false) {
  try {
    if (refresh) await refreshSession();
    dialog.showModal();
  } catch (error) {
    showError(error);
  }
}

async function chooseFiles() {
  if (appState.importController || appState.pickerInFlight) return;

  appState.pickerInFlight = true;
  ui.chooseFiles.disabled = true;
  document.querySelector('#import-more').disabled = true;
  ui.cancelImport.hidden = false;
  ui.cancelImport.disabled = true;
  ui.cancelImport.textContent = 'Use the picker to cancel';
  ui.importCopy.textContent =
    'Choose up to 100 files in the computer’s file picker…';

  setVisible(ui.importStatus, true);

  try {
    const selection = await requestJson('/api/import/pick', { method: 'POST' });

    if (selection.files.length) {
      await importFiles(selection);
    } else {
      setVisible(ui.importStatus, false);
    }
  } catch (error) {
    setVisible(ui.importStatus, false);
    showError(error);
  } finally {
    appState.pickerInFlight = false;

    if (!appState.importController) {
      ui.chooseFiles.disabled = false;
      document.querySelector('#import-more').disabled = false;
      ui.cancelImport.disabled = false;
      ui.cancelImport.textContent = 'Cancel import';
    }
  }
}

ui.chooseFiles.addEventListener('click', chooseFiles);

document.querySelector('#cancel-import').addEventListener('click', () => {
  if (!appState.importController) return;

  appState.importController.cancelRequested = true;
  ui.cancelImport.disabled = true;
  ui.importCopy.textContent = 'Finishing the current file, then cancelling…';
});

document.querySelector('#import-more').addEventListener('click', chooseFiles);
document.querySelector('#keep-button').addEventListener('click', () => decide('keep'));
document.querySelector('#mark-button').addEventListener('click', () => decide('mark'));
document.querySelector('#undo-button').addEventListener('click', undoDecision);
document.querySelector('#complete-undo').addEventListener('click', undoDecision);

document.querySelector('#pause-button').addEventListener('click', () => {
  if (appState.cooldown) return;

  appState.paused = !appState.paused;
  updateScreen();
});

document.querySelector('#marked-open').addEventListener('click', async () => {
  await refreshSession();
  await renderMarkedDialog();
  ui.markedDialog.showModal();
});

document.querySelector('#complete-marked').addEventListener('click', async () => {
  await refreshSession();
  await renderMarkedDialog();
  ui.markedDialog.showModal();
});

document.querySelector('#trash-open').addEventListener('click', async () => {
  await refreshSession();
  renderTrashDialog();
  ui.trashDialog.showModal();
});

document.querySelector('#complete-trash').addEventListener('click', async () => {
  await refreshSession();
  renderTrashDialog();
  ui.trashDialog.showModal();
});

document.querySelector('#storage-open').addEventListener('click', () => {
  openDialog(ui.storageDialog, true);
});

document.querySelector('#storage-footer').addEventListener('click', () => {
  openDialog(ui.storageDialog, true);
});

document.querySelector('#clear-open').addEventListener('click', () => {
  document.querySelector('#clear-phrase').value = '';
  document.querySelector('#confirm-clear').disabled = true;
  ui.clearDialog.showModal();
});

document.querySelector('#move-trash').addEventListener('click', () => {
  if (!appState.selectedMarkedIds.size) return;

  const items = [...appState.selectedMarkedIds].map(
    id => appState.markedItems.get(id),
  );

  const cleanupOnly = items.every(item => item.original_deleted);

  document.querySelector('#finalize-heading').textContent = cleanupOnly
    ? 'Finish removing Baleen’s selected copies?'
    : 'Permanently delete selected originals?';

  document.querySelector('#finalize-copy').textContent = cleanupOnly
    ? 'The originals were already deleted. This removes the remaining Baleen copies and review entries.'
    : `This permanently removes ${appState.selectedMarkedIds.size} selected original${appState.selectedMarkedIds.size === 1 ? '' : 's'} from their folders and deletes Baleen’s copies. There is no Trash or undo.`;

  const phrase = document.querySelector('#delete-phrase');

  const expectedPhrase = cleanupOnly
    ? 'FINISH BALEEN CLEANUP'
    : 'DELETE SELECTED ORIGINALS';

  phrase.value = '';
  phrase.disabled = false;
  phrase.dataset.expected = expectedPhrase;

  const phraseLabel = document.querySelector('#delete-phrase-label');

  phraseLabel.replaceChildren(
    document.createTextNode('Type '),
    buildElement('strong', '', expectedPhrase),
    document.createTextNode(' to continue'),
  );

  document.querySelector('#confirm-finalize').disabled = true;
  document.querySelector('#confirm-finalize').hidden = false;
  document.querySelector('#confirm-finalize').textContent = cleanupOnly
    ? 'Finish cleanup'
    : 'Delete originals permanently';

  document.querySelector('[data-close="finalize-dialog"]').textContent =
    'Keep reviewing';

  setVisible(document.querySelector('#delete-progress'), false);

  ui.markedDialog.close();
  ui.finalizeDialog.showModal();
});

document.querySelector('#confirm-finalize').addEventListener('click', async () => {
  const ids = [...appState.selectedMarkedIds];
  const phrase = document.querySelector('#delete-phrase');

  if (!ids.length || phrase.value !== phrase.dataset.expected) return;

  const confirmButton = document.querySelector('#confirm-finalize');
  const progress = document.querySelector('#delete-progress');

  appState.permanentDeleteInFlight = true;

  document
    .querySelectorAll('[data-close="finalize-dialog"]')
    .forEach(button => {
      button.disabled = true;
    });

  phrase.disabled = true;
  confirmButton.disabled = true;

  progress.textContent =
    `Checking and deleting ${ids.length} selected file${ids.length === 1 ? '' : 's'}… This may take a little while for a large batch.`;

  setVisible(progress, true);

  try {
    const result = { deleted: [], failed: [] };

    for (let index = 0; index < ids.length; index += 1) {
      const item = appState.markedItems.get(ids[index]);

      progress.textContent =
        `Checking and deleting ${index + 1} of ${ids.length}: ${item?.name || 'selected file'}…`;

      const itemResult = await requestJson('/api/permanent-delete', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          confirmation: phrase.dataset.expected,
          ids: [ids[index]],
        }),
      });

      result.deleted.push(...itemResult.deleted);
      result.failed.push(...itemResult.failed);

      if (itemResult.deleted.length) {
        appState.canUndo = false;
      }
    }

    await refreshSession();
    await renderMarkedDialog();

    appState.permanentDeleteInFlight = false;

    document
      .querySelectorAll('[data-close="finalize-dialog"]')
      .forEach(button => {
        button.disabled = false;
      });

    phrase.disabled = true;

    document.querySelector('#finalize-heading').textContent =
      result.failed.length
        ? 'Some items need attention'
        : 'Deletion complete';

    document.querySelector('#finalize-copy').textContent =
      result.failed.length
        ? 'Completed items are gone. Remaining items stay in the marked list; their status shows whether the original or only Baleen’s copy still needs cleanup.'
        : 'The selected originals were removed from their folders, and Baleen’s copies and review records were removed.';

    progress.textContent =
      `${result.deleted.length} completed · ${result.failed.length} need attention`;

    document.querySelector('#confirm-finalize').hidden = true;

    document.querySelector('[data-close="finalize-dialog"]').textContent =
      'Done';

    updateScreen();
  } catch (error) {
    appState.permanentDeleteInFlight = false;

    document
      .querySelectorAll('[data-close="finalize-dialog"]')
      .forEach(button => {
        button.disabled = false;
      });

    await refreshSession().catch(() => {});
    renderMarkedDialog();

    document.querySelector('#finalize-heading').textContent =
      'Could not confirm the result';

    document.querySelector('#finalize-copy').textContent =
      'Baleen refreshed its marked list. Check the remaining items there before retrying.';

    progress.textContent =
      error.message || 'Baleen could not complete the deletion.';

    phrase.disabled = true;
    confirmButton.hidden = true;

    document.querySelector('[data-close="finalize-dialog"]').textContent =
      'Done';
  }
});

ui.finalizeDialog.addEventListener('cancel', event => {
  if (appState.permanentDeleteInFlight) {
    event.preventDefault();
  }
});

document.querySelector('#delete-phrase').addEventListener('input', event => {
  document.querySelector('#confirm-finalize').disabled =
    appState.permanentDeleteInFlight ||
    event.currentTarget.value !== event.currentTarget.dataset.expected;
});

document.querySelector('#clear-phrase').addEventListener('input', event => {
  document.querySelector('#confirm-clear').disabled =
    event.currentTarget.value !== 'CLEAR BALEEN DATA';
});

document.querySelector('#confirm-clear').addEventListener('click', async () => {
  if (document.querySelector('#clear-phrase').value !== 'CLEAR BALEEN DATA') {
    return;
  }

  try {
    appState.session = await requestJson('/api/clear', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ confirmation: 'CLEAR BALEEN DATA' }),
    });

    appState.canUndo = false;
    ui.clearDialog.close();
    ui.storageDialog.close();
    updateScreen();
  } catch (error) {
    showError(error);
  }
});

document.querySelectorAll('[data-close]').forEach(button => {
  button.addEventListener('click', () => {
    document.getElementById(button.dataset.close).close();
  });
});

document.querySelectorAll('dialog').forEach(dialog => {
  dialog.addEventListener('click', event => {
    if (
      event.target === dialog &&
      !(dialog === ui.finalizeDialog && appState.permanentDeleteInFlight)
    ) {
      dialog.close();
    }
  });
});

document.addEventListener('keydown', event => {
  if (event.altKey || event.ctrlKey || event.metaKey || event.repeat) return;
  if (event.key === 'Escape') return;

  if (
    event.target instanceof HTMLElement &&
    (
      event.target.isContentEditable ||
      event.target.closest('button,a,select,[role="button"]')
    )
  ) {
    return;
  }

  if (
    event.target instanceof HTMLInputElement ||
    event.target instanceof HTMLTextAreaElement ||
    document.querySelector('dialog[open]')
  ) {
    return;
  }

  if (event.key.toLowerCase() === 'k') {
    event.preventDefault();
    decide('keep');
  }

  if (event.key.toLowerCase() === 'm') {
    event.preventDefault();
    decide('mark');
  }

  if (event.key === ' ') {
    event.preventDefault();
    appState.paused = !appState.paused;
    updateScreen();
  }

  if (event.key.toLowerCase() === 'z') {
    event.preventDefault();
    undoDecision();
  }
});

ui.stage.addEventListener('pointerdown', event => {
  appState.touchStart = {
    x: event.clientX,
    y: event.clientY,
  };
});

ui.stage.addEventListener('pointerup', event => {
  if (!appState.touchStart) return;

  const deltaX = event.clientX - appState.touchStart.x;
  const deltaY = event.clientY - appState.touchStart.y;

  appState.touchStart = null;

  if (
    Math.abs(deltaX) > 85 &&
    Math.abs(deltaX) > Math.abs(deltaY) * 1.3
  ) {
    decide(deltaX > 0 ? 'keep' : 'mark');
  }
});

ui.stage.addEventListener('pointercancel', () => {
  appState.touchStart = null;
});

refreshSession().catch(showError);