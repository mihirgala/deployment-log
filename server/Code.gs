/**
 * Deployment Log – Google Apps Script web app
 * --------------------------------------------
 * Receives deployment records from the "Deployment Log" IDE extension and
 * appends them to the current month's tab (e.g. "Dec'26").
 *
 * Setup (sheet owner, once):
 *   1. Open the Google Sheet → Extensions → Apps Script.
 *   2. Replace the contents of Code.gs with this file and save.
 *   3. Project Settings (gear icon) → Script Properties → add
 *        TEAM_KEY = <a long random string you share with developers>
 *   4. Deploy → New deployment → type "Web app"
 *        Execute as: Me
 *        Who has access: Anyone
 *      Copy the Web app URL and share it, with the TEAM_KEY, with developers.
 *
 * Columns are matched by header name, so their order in the sheet does not
 * matter. Header line breaks and spacing are ignored when matching.
 */

// ---- Configuration ---------------------------------------------------------

/** Tab name format: Dec'26. (In date patterns '' is a literal apostrophe.) */
var SHEET_NAME_FORMAT = "MMM''yy";

/** How many rows from the top to search for the header row. */
var HEADER_SEARCH_ROWS = 20;

/**
 * Record field → header prefix it matches (compared after normalising:
 * lower-case, letters and digits only). A header matches when it STARTS with
 * the prefix, so "To Be Deployed On Date (If empty means on priority)" matches
 * "tobedeployedondate".
 */
var FIELDS = {
  project:            'project',
  environment:        'environment',
  frontendBackend:    'frontendbackend',
  branch:             'branchname',
  commitId:           'commitid',
  buildRequired:      'buildrequired',
  packageInstall:     'packageinstall',
  additionalComments: 'additionalcomments',
  deployerName:       'deployername',
  deployerComments:   'deployercomments',
  deployedStatus:     'deployedstatus',
  checkStatus:        'checkstatus',
  requestDate:        'requestdate',
  toBeDeployedOn:     'tobedeployedondate'
};

/** Status values used by the deployment notification workflow. */
var DEFAULT_STATUS = 'ToDo';
var DONE_STATUS = 'Done';

/** Fields that must exist as columns. Commit ID is added automatically if missing. */
var REQUIRED_FIELDS = ['project', 'environment', 'branch', 'requestDate'];

/** If the Commit ID column is missing, insert it right after this field's column. */
var COMMIT_COLUMN_HEADER = 'Commit ID';
var COMMIT_COLUMN_AFTER = 'branch';

/** Field whose last non-empty cell marks the last record in a tab. */
var ANCHOR_FIELD = 'project';

// ---- Web app entry points --------------------------------------------------

function doGet() {
  return json_({ ok: true, service: 'deployment-log', version: 2 });
}

function doPost(e) {
  try {
    var body = JSON.parse((e && e.postData && e.postData.contents) || '{}');
    var key = PropertiesService.getScriptProperties().getProperty('TEAM_KEY');
    if (!key) return json_({ ok: false, error: 'TEAM_KEY is not set in Script Properties.' });
    if (body.key !== key) return json_({ ok: false, error: 'Invalid team key.' });

    var ss = SpreadsheetApp.openById('1q6hbsZGwTI63gxmQhwjEUtAPMiXGO3ImPIGxaPZArUg');
    if (body.action === 'lastCommit') return json_(lastCommit_(ss, body));
    if (body.action === 'pending') return json_(pending_(ss));
    if (body.action === 'log' || body.action === 'markDeployed' || body.action === 'markChecked') {
      var lock = LockService.getScriptLock();
      lock.waitLock(30000); // one writer at a time
      try {
        if (body.action === 'log') return json_(logDeployment_(ss, body));
        if (body.action === 'markDeployed') return json_(markDeployed_(ss, body));
        return json_(markChecked_(ss, body));
      } finally {
        lock.releaseLock();
      }
    }
    return json_({ ok: false, error: 'Unknown action: ' + body.action });
  } catch (err) {
    return json_({ ok: false, error: String(err && err.message || err) });
  }
}

// ---- Actions ---------------------------------------------------------------

/** Append one record. Returns {ok, sheet, row, url} or {ok:false, duplicate:{...}}. */
function logDeployment_(ss, body) {
  var r = body.record || {};
  if (!r.project || !r.environment || !r.branch || !r.commitId) {
    return { ok: false, error: 'project, environment, branch and commitId are required.' };
  }
  var tz = ss.getSpreadsheetTimeZone();
  var now = new Date();
  var sheetName = Utilities.formatDate(now, tz, SHEET_NAME_FORMAT);

  if (!body.force) {
    var dup = findDuplicate_(ss, now, tz, r);
    if (dup) return { ok: false, duplicate: dup };
  }

  var sheet = findSheet_(ss, sheetName) || createMonthSheet_(ss, now, tz, sheetName);
  var layout = readLayout_(sheet);
  if (!layout.cols.commitId) {
    addCommitColumn_(sheet, layout);
    layout = readLayout_(sheet);
  }
  var missing = REQUIRED_FIELDS.filter(function (f) { return !layout.cols[f]; });
  if (missing.length) {
    return { ok: false, error: 'Tab "' + sheet.getName() + '" has no column for: ' + missing.join(', ') };
  }

  var row = lastRecordRow_(sheet, layout) + 1;
  var values = {
    project: r.project,
    environment: r.environment,
    frontendBackend: r.frontendBackend || '',
    branch: r.branch,
    commitId: r.commitId,
    buildRequired: r.buildRequired || '',
    packageInstall: r.packageInstall || '',
    additionalComments: r.additionalComments || '',
    deployerName: r.deployerName || '',
    requestDate: parseDate_(r.requestDate) || now,
    toBeDeployedOn: parseDate_(r.toBeDeployedOn) || '',
    deployedStatus: DEFAULT_STATUS,
    checkStatus: DEFAULT_STATUS
  };
  // Check every value against the column's dropdown first, so a rejected
  // value never leaves a half-written row.
  var cells = [];
  var problems = [];
  Object.keys(values).forEach(function (field) {
    var col = layout.cols[field];
    if (!col) return;
    var cell = sheet.getRange(row, col);
    // Keep existing status formulas intact; only seed blank status cells.
    if ((field === 'deployedStatus' || field === 'checkStatus') && cell.getFormula() !== '') return;
    var v = fitDropdown_(cell, values[field]);
    if (v.error) problems.push(headerName_(sheet, layout, col) + ': ' + v.error);
    else cells.push({ field: field, cell: cell, value: v.value });
  });
  if (problems.length) return { ok: false, error: problems.join(' | ') };

  // Write cell by cell so formulas / dropdowns in other columns (Deployer
  // Name, status columns, Deployer Comments...) are left untouched.
  var written = [];
  try {
    cells.forEach(function (c) {
      // Commit hashes like "1234e567" would otherwise be read as numbers.
      if (c.field === 'commitId') c.cell.setNumberFormat('@');
      c.cell.setValue(safeText_(c.value));
      written.push(c.cell);
    });
  } catch (err) {
    written.forEach(function (cell) { try { cell.setValue(''); } catch (e) {} });
    throw err;
  }

  return {
    ok: true,
    sheet: sheet.getName(),
    row: row,
    url: ss.getUrl() + '#gid=' + sheet.getSheetId() + '&range=A' + row
  };
}

/** The most recently logged commit for a project + environment (this or last month). */
function lastCommit_(ss, body) {
  var tz = ss.getSpreadsheetTimeZone();
  var sheets = recentMonthSheets_(ss, new Date(), tz);
  for (var i = 0; i < sheets.length; i++) {
    var layout = tryLayout_(sheets[i]);
    if (!layout) continue; // a tab in another format: skip it for lookups
    var c = layout.cols;
    if (!c.commitId || !c.project || !c.environment) continue;
    var rows = dataRows_(sheets[i], layout);
    for (var j = rows.length - 1; j >= 0; j--) {
      if (same_(rows[j][c.project - 1], body.project) &&
          same_(rows[j][c.environment - 1], body.environment) &&
          rows[j][c.commitId - 1]) {
        return { ok: true, commitId: String(rows[j][c.commitId - 1]).trim() };
      }
    }
  }
  return { ok: true, commitId: null };
}

/** Open deployment rows (not both Deployed Status and Check Status Done), newest first. */
function pending_(ss) {
  var tz = ss.getSpreadsheetTimeZone();
  var sheets = recentMonthSheets_(ss, new Date(), tz);
  var out = [];
  for (var i = 0; i < sheets.length; i++) {
    var layout = tryLayout_(sheets[i]);
    if (!layout) continue;
    var c = layout.cols;
    if (!c.project || !c.environment || !c.deployedStatus || !c.checkStatus) continue;
    var rows = dataRows_(sheets[i], layout);
    for (var j = rows.length - 1; j >= 0; j--) {
      var r = rows[j];
      var deployed = statusValue_(r[c.deployedStatus - 1]);
      var check = statusValue_(r[c.checkStatus - 1]);
      if (isDone_(deployed) && isDone_(check)) continue;
      if (!field_(r, c.project)) continue; // blank template rows are not requests
      var rowNumber = layout.headerRow + 1 + j;
      out.push({
        sheet: sheets[i].getName(),
        row: rowNumber,
        url: rowUrl_(ss, sheets[i], rowNumber),
        project: field_(r, c.project),
        environment: field_(r, c.environment),
        branch: field_(r, c.branch),
        commitId: field_(r, c.commitId),
        deployerName: field_(r, c.deployerName),
        deployerComments: field_(r, c.deployerComments),
        additionalComments: field_(r, c.additionalComments),
        requestDate: dateValue_(r, c.requestDate, tz),
        toBeDeployedOn: dateValue_(r, c.toBeDeployedOn, tz),
        deployedStatus: deployed,
        checkStatus: check
      });
      if (out.length >= 200) return { ok: true, rows: out };
    }
  }
  return { ok: true, rows: out };
}

/** Deployer acknowledges a pending row from the notification. */
function markDeployed_(ss, body) {
  return updateStatus_(ss, body, 'deployedStatus');
}

/** Requester marks Check Status Done after Deployed Status is Done. */
function markChecked_(ss, body) {
  return updateStatus_(ss, body, 'checkStatus');
}

/**
 * Set one status cell to Done after verifying the sheet tab, row, project and
 * commit still match what the client saw. The caller holds the script lock.
 */
function updateStatus_(ss, body, target) {
  var rowNumber = Number(body.row);
  if (!body.sheet || !(rowNumber >= 2) || Math.floor(rowNumber) !== rowNumber) {
    return { ok: false, error: 'sheet and row are required.' };
  }
  var sheet = findSheet_(ss, body.sheet);
  if (!sheet) return { ok: false, error: 'Tab "' + body.sheet + '" was not found.' };
  var layout = readLayout_(sheet);
  var c = layout.cols;
  if (!c.project || !c.deployedStatus || !c.checkStatus) {
    return { ok: false, error: 'Tab "' + sheet.getName() + '" needs Project, Deployed Status and Check Status columns.' };
  }
  var last = lastRecordRow_(sheet, layout);
  if (rowNumber <= layout.headerRow || rowNumber > last) {
    return { ok: false, error: 'Row ' + rowNumber + ' is no longer a deployment record. Pending rows were refreshed.' };
  }
  var row = sheet.getRange(rowNumber, 1, 1, layout.lastCol).getValues()[0];
  if (!body.project || !same_(row[c.project - 1], body.project) ||
      (c.commitId && !commitMatches_(row[c.commitId - 1], body.commitId))) {
    return { ok: false, error: 'Row ' + rowNumber + ' changed since it was loaded. Pending rows were refreshed.' };
  }

  var deployed = statusValue_(row[c.deployedStatus - 1]);
  var check = statusValue_(row[c.checkStatus - 1]);
  if (target === 'checkStatus') {
    if (!isDone_(deployed)) {
      return { ok: false, error: 'Deployed Status is not Done yet.' };
    }
    if (isDone_(check)) {
      return { ok: true, sheet: sheet.getName(), row: rowNumber, url: rowUrl_(ss, sheet, rowNumber),
               deployedStatus: deployed, checkStatus: check };
    }
  } else if (isDone_(deployed)) {
    return { ok: true, sheet: sheet.getName(), row: rowNumber, url: rowUrl_(ss, sheet, rowNumber),
             deployedStatus: deployed, checkStatus: check };
  }

  var col = c[target];
  var cell = sheet.getRange(rowNumber, col);
  if (cell.getFormula() !== '') {
    return { ok: false, error: headerName_(sheet, layout, col) + ' is driven by a formula. Update it in the sheet.' };
  }
  var fitted = fitDropdown_(cell, DONE_STATUS);
  if (fitted.error) {
    return { ok: false, error: headerName_(sheet, layout, col) + ': ' + fitted.error };
  }
  cell.setValue(safeText_(fitted.value));

  var note = String(body.comment || '').trim();
  if (target === 'deployedStatus' && note && c.deployerComments) {
    var cc = sheet.getRange(rowNumber, c.deployerComments);
    if (cc.getFormula() === '') {
      var oldNote = String(cc.getValue() || '').trim();
      cc.setValue(safeText_(oldNote ? oldNote + ' | ' + note : note));
    }
  }

  if (target === 'deployedStatus') deployed = DONE_STATUS;
  else check = DONE_STATUS;
  return {
    ok: true,
    sheet: sheet.getName(),
    row: rowNumber,
    url: rowUrl_(ss, sheet, rowNumber),
    deployedStatus: deployed,
    checkStatus: check
  };
}

// ---- Helpers ---------------------------------------------------------------

function findDuplicate_(ss, now, tz, r) {
  var sheets = recentMonthSheets_(ss, now, tz);
  for (var i = 0; i < sheets.length; i++) {
    var layout = tryLayout_(sheets[i]);
    if (!layout) continue; // a tab in another format: skip it for lookups
    var c = layout.cols;
    if (!c.commitId || !c.environment) continue;
    var rows = dataRows_(sheets[i], layout);
    for (var j = 0; j < rows.length; j++) {
      var logged = String(rows[j][c.commitId - 1]).trim();
      if (logged && commitMatches_(logged, r.commitId) &&
          same_(rows[j][c.environment - 1], r.environment) &&
          (!c.project || same_(rows[j][c.project - 1], r.project))) {
        var d = c.requestDate ? rows[j][c.requestDate - 1] : '';
        return {
          sheet: sheets[i].getName(),
          row: layout.headerRow + 1 + j,
          requestDate: d instanceof Date ? Utilities.formatDate(d, tz, 'dd-MMM-yyyy') : String(d)
        };
      }
    }
  }
  return null;
}

/** This month's tab and last month's tab, if they exist. */
function recentMonthSheets_(ss, now, tz) {
  var out = [];
  for (var back = 0; back < 2; back++) {
    var s = findSheet_(ss, Utilities.formatDate(monthsBack_(now, back), tz, SHEET_NAME_FORMAT));
    if (s) out.push(s);
  }
  return out;
}

/** Create the tab for a new month by copying the newest earlier month's tab. */
function createMonthSheet_(ss, now, tz, sheetName) {
  var source = null;
  for (var back = 1; back <= 12 && !source; back++) {
    var candidate = findSheet_(ss, Utilities.formatDate(monthsBack_(now, back), tz, SHEET_NAME_FORMAT));
    if (candidate && tryLayout_(candidate)) source = candidate;
  }
  if (!source) throw new Error('Tab "' + sheetName + '" does not exist, and no earlier month tab with a "Project" and "Environment" header was found to copy. Create the "' + sheetName + '" tab by hand with the header row.');

  var sheet = source.copyTo(ss).setName(sheetName);
  // Place it next to the source tab: in front if tabs run newest-first, after otherwise.
  var srcIndex = source.getIndex(); // 1-based
  ss.setActiveSheet(sheet);
  ss.moveActiveSheet(srcIndex === 1 ? 1 : srcIndex + 1);

  // Clear old records but keep formatting, dropdowns and formulas.
  var layout = readLayout_(sheet);
  var first = layout.headerRow + 1;
  var last = sheet.getLastRow();
  if (last >= first) {
    var range = sheet.getRange(first, 1, last - first + 1, sheet.getLastColumn());
    var formulas = range.getFormulas();
    range.setValues(formulas.map(function (row) {
      return row.map(function (f) { return f || ''; });
    }));
  }
  return sheet;
}

/** Find the header row and map each field to its 1-based column number. */
function readLayout_(sheet) {
  var lastCol = Math.max(sheet.getLastColumn(), 1);
  var top = sheet.getRange(1, 1, Math.min(HEADER_SEARCH_ROWS, Math.max(sheet.getLastRow(), 1)), lastCol).getValues();
  for (var r = 0; r < top.length; r++) {
    var cols = {};
    top[r].forEach(function (h, i) {
      var n = norm_(h);
      if (!n) return;
      Object.keys(FIELDS).forEach(function (field) {
        if (!cols[field] && n.indexOf(FIELDS[field]) === 0) cols[field] = i + 1;
      });
    });
    if (cols.project && cols.environment) return { headerRow: r + 1, cols: cols, lastCol: lastCol };
  }
  var seen = [];
  top.forEach(function (row, i) {
    var cells = row.map(function (v) { return String(v).replace(/\s+/g, ' ').trim(); }).filter(String);
    if (cells.length) seen.push('row ' + (i + 1) + ': ' + cells.slice(0, 4).join(' | '));
  });
  throw new Error('Could not find the header row in tab "' + sheet.getName() + '". It needs cells starting with "Project" and "Environment" in the first ' +
    HEADER_SEARCH_ROWS + ' rows. Found: ' + (seen.slice(0, 3).join('; ') || 'nothing (tab is empty)'));
}

/** Like readLayout_, but returns null instead of failing. */
function tryLayout_(sheet) {
  try { return readLayout_(sheet); } catch (e) { return null; }
}

function addCommitColumn_(sheet, layout) {
  var after = layout.cols[COMMIT_COLUMN_AFTER] || layout.lastCol;
  sheet.insertColumnAfter(after);
  var header = sheet.getRange(layout.headerRow, after + 1);
  sheet.getRange(layout.headerRow, after).copyTo(header, SpreadsheetApp.CopyPasteType.PASTE_FORMAT, false);
  header.setValue(COMMIT_COLUMN_HEADER);
}

/** Values of all rows below the header, up to the last row with content. */
function dataRows_(sheet, layout) {
  var last = lastRecordRow_(sheet, layout);
  if (last <= layout.headerRow) return [];
  return sheet.getRange(layout.headerRow + 1, 1, last - layout.headerRow, layout.lastCol).getValues();
}

/** Last row with a value in the anchor (Project) column; header row if none. */
function lastRecordRow_(sheet, layout) {
  var col = layout.cols[ANCHOR_FIELD];
  var last = sheet.getLastRow();
  if (last <= layout.headerRow) return layout.headerRow;
  var vals = sheet.getRange(layout.headerRow + 1, col, last - layout.headerRow, 1).getValues();
  for (var i = vals.length - 1; i >= 0; i--) {
    if (String(vals[i][0]).trim() !== '') return layout.headerRow + 1 + i;
  }
  return layout.headerRow;
}

/**
 * Find a tab by name, tolerating curly apostrophes (Dec’26), backticks,
 * letter case and stray spaces.
 */
function findSheet_(ss, name) {
  var exact = ss.getSheetByName(name);
  if (exact) return exact;
  var want = tabKey_(name);
  var all = ss.getSheets();
  for (var i = 0; i < all.length; i++) {
    if (tabKey_(all[i].getName()) === want) return all[i];
  }
  return null;
}

function tabKey_(n) {
  return String(n).replace(/[‘’ʼ`´]/g, "'").replace(/\s+/g, '').toLowerCase();
}

/**
 * If the cell has a dropdown, return the dropdown option matching the value
 * (ignoring case and spacing, so "Uat" fits "UAT"). Values not in a
 * reject-input dropdown produce an error instead of a failed write.
 */
function fitDropdown_(cell, value) {
  if (value === '' || value === null || value instanceof Date) return { value: value };
  var rule = cell.getDataValidation();
  if (!rule) return { value: value };
  var type = rule.getCriteriaType();
  var T = SpreadsheetApp.DataValidationCriteria;
  var options;
  if (type === T.VALUE_IN_LIST) {
    options = rule.getCriteriaValues()[0] || [];
  } else if (type === T.VALUE_IN_RANGE) {
    options = [].concat.apply([], rule.getCriteriaValues()[0].getValues());
  } else {
    return { value: value };
  }
  options = options.map(String).filter(function (o) { return o.trim() !== ''; });
  for (var i = 0; i < options.length; i++) {
    if (options[i] === String(value)) return { value: options[i] };
  }
  for (var j = 0; j < options.length; j++) {
    if (norm_(options[j]) === norm_(value)) return { value: options[j] };
  }
  if (rule.getAllowInvalid()) return { value: value };
  return { error: '"' + value + '" is not one of the dropdown options (' + options.join(', ') + ')' };
}

/** Stop text such as "- run migrations" or "=x" being read as a formula. */
function safeText_(v) {
  return typeof v === 'string' && /^[=+\-@]/.test(v) ? "'" + v : v;
}

function headerName_(sheet, layout, col) {
  return String(sheet.getRange(layout.headerRow, col).getValues()[0][0]).replace(/\s+/g, ' ').trim();
}

function monthsBack_(d, n) {
  return new Date(d.getFullYear(), d.getMonth() - n, 1, 12);
}

/** "2026-12-17" → Date (local, noon to avoid timezone edge cases). */
function parseDate_(s) {
  var m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(String(s || ''));
  return m ? new Date(+m[1], +m[2] - 1, +m[3], 12) : null;
}

/** Short and full hashes match each other (a prefix of at least 7 characters). */
function commitMatches_(a, b) {
  a = String(a).trim().toLowerCase(); b = String(b).trim().toLowerCase();
  if (!a && !b) return true; // rows logged without a commit id
  var n = Math.min(a.length, b.length);
  return n >= 7 && a.slice(0, n) === b.slice(0, n);
}

function norm_(s) { return String(s).toLowerCase().replace(/[^a-z0-9]/g, ''); }
function same_(a, b) { return norm_(a) === norm_(b); }

function field_(row, col) {
  return col ? String(row[col - 1] === null || row[col - 1] === undefined ? '' : row[col - 1]).trim() : '';
}

/** Trimmed status cell value, defaulting blank cells to ToDo. */
function statusValue_(value) {
  var text = String(value === null || value === undefined ? '' : value).trim();
  return text || DEFAULT_STATUS;
}

function isDone_(value) {
  return norm_(value) === 'done';
}

function dateValue_(row, col, tz) {
  if (!col) return '';
  var value = row[col - 1];
  if (value instanceof Date) return Utilities.formatDate(value, tz, 'yyyy-MM-dd');
  return String(value === null || value === undefined ? '' : value).trim();
}

function rowUrl_(ss, sheet, rowNumber) {
  return ss.getUrl() + '#gid=' + sheet.getSheetId() + '&range=A' + rowNumber;
}

function json_(obj) {
  return ContentService.createTextOutput(JSON.stringify(obj)).setMimeType(ContentService.MimeType.JSON);
}
