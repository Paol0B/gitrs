// Parses a GitLab unified diff ("@@ -a,b +c,d @@" hunks) into rows with old/new line numbers.
export function parseDiff(text) {
  const rows = [];
  let oldN = 0;
  let newN = 0;
  let inHunk = false;
  for (const line of (text || '').split('\n')) {
    if (line.startsWith('@@')) {
      const m = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
      if (m) {
        oldN = Number(m[1]);
        newN = Number(m[2]);
        inHunk = true;
      }
      rows.push({ type: 'hunk', text: line });
    } else if (!inHunk) {
      // diff --git / --- / +++ headers, if any
    } else if (line.startsWith('+')) rows.push({ type: 'new', newLine: newN++, text: line.slice(1) });
    else if (line.startsWith('-')) rows.push({ type: 'old', oldLine: oldN++, text: line.slice(1) });
    else if (line.startsWith(' ')) rows.push({ type: 'context', oldLine: oldN++, newLine: newN++, text: line.slice(1) });
    else if (line.startsWith('\\')) rows.push({ type: 'meta', text: line });
  }
  return rows;
}

// GitLab position line fields for a diff row.
export function rowLines(row) {
  return {
    old_line: row.type === 'new' ? null : row.oldLine,
    new_line: row.type === 'old' ? null : row.newLine,
  };
}

// True when a diff note position points at this row.
export function rowMatches(row, pos) {
  if (pos.new_line !== null && pos.new_line !== undefined) return row.type !== 'old' && row.newLine === pos.new_line;
  return row.type === 'old' && row.oldLine === pos.old_line;
}
