export function validCheckPattern(pattern: unknown): boolean {
  if (typeof pattern !== 'string' || [...pattern].length > 256) return false;
  try {
    new RegExp(pattern, 'u');
  } catch {
    return false;
  }
  // Escapes and character classes are atoms, even when they contain '+'.
  // Use fixed-width hex escapes across engines. A hyphen may be
  // escaped only inside a class. Escaped brackets never change scope.
  const tokens: string[] = [];
  let classStart = -1;
  let contentStart = -1;
  // Read each class once, including its escaped delimiters. Both checks
  // below use the same atom boundaries.
  const parts =
    /\\(?:u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|(.))|\[\^?|\(\?[:!=]?|(?:[+*?]|\{\d+(?:,\d*)?\})\??|./gsu;
  for (const match of pattern.matchAll(parts)) {
    const [token, escape] = match;
    const start = match.index;
    if (token.startsWith('[')) {
      if (classStart !== -1) return false;
      classStart = start;
      contentStart = start + token.length;
      continue;
    }
    if (token === ']') {
      if (classStart === -1 || start === contentStart) return false;
      tokens.push(pattern.slice(classStart, start + 1));
      classStart = -1;
      continue;
    }
    if (/^\\u[dD][89a-fA-F]/u.test(token)) return false;
    if (
      escape &&
      !'bBdDfnrsStvwW^$\\.*+?()[]{}|/'.includes(escape) &&
      !(escape === '-' && classStart !== -1)
    )
      return false;
    if (classStart === -1) tokens.push(token);
    else if (
      pattern.startsWith('&&', start) ||
      pattern.startsWith('---', start) ||
      (start !== contentStart && pattern.startsWith('--', start))
    )
      return false;
  }
  // A repeated group may contain unbounded repeats only if its maximum is 0 or 1.
  const groups = [false];
  let closed = false;
  let quantified = false;
  for (const token of tokens) {
    const repeat = '*+?{'.includes(token[0]);
    if (token === '(?') return false;
    if (token.startsWith('(')) groups.push(false);
    else if (token === ')') {
      closed = groups.pop()!;
      groups[groups.length - 1] ||= closed;
    } else if (repeat) {
      if (quantified || token === '{') return false;
      const [, min, range] = /^\{([0-9]+)(,[0-9]*)?\}/.exec(token) ?? [];
      const upper = range === undefined ? min : range.slice(1);
      const max = token[0] === '?' ? 1 : upper ? Number(upper) : Infinity;
      if (Number(min) > 65535 || Number(upper) > 65535 || (closed && max > 1))
        return false;
      groups[groups.length - 1] ||= max === Infinity;
    }
    if (token !== ')') closed = false;
    quantified = repeat;
  }
  return safeRepeats(pattern, tokens);
}

// The input has already passed the bounded syntax check. Test character
// classes only against single code points at interval boundaries.
function safeRepeats(pattern: string, tokens: string[]) {
  // Include both sides of every non-ASCII \s interval, even when
  // neither character appears literally in the declaration.
  const points = new Set([
    ...Array.from({ length: 129 }, (_, n) => n),
    0xa0,
    0xa1,
    0x1680,
    0x1681,
    0x2000,
    0x200b,
    0x2028,
    0x202a,
    0x202f,
    0x2030,
    0x205f,
    0x2060,
    0x3000,
    0x3001,
    0xfeff,
    0xff00,
  ]);
  for (const ch of pattern.replace(
    /\\(?:u([\da-f]{4})|x([\da-f]{2}))/gi,
    (_, u, x) => String.fromCodePoint(parseInt(u ?? x, 16)),
  )) {
    const n = ch.codePointAt(0)!;
    points.add(n);
    if (n < 0x10ffff) points.add(n + 1);
  }
  const overlap = (a: Set<number>, b: Set<number>) =>
    [...a].some((n) => b.has(n));
  let i = 0,
    safe = true;
  function group(): {
    first: Set<number>;
    chars: Set<number>;
    empty: boolean;
    ambiguous: boolean;
    repeated: boolean;
  } {
    const first = new Set<number>(),
      chars = new Set<number>();
    let empty = false,
      ambiguous = false;
    let terms = 0,
      repeated = false,
      nestedAlternatives = false;
    for (;;) {
      let nullable = true;
      const branch = new Set<number>(),
        previous = new Set<number>();
      while (i < tokens.length && ![')', '|'].includes(tokens[i]!)) {
        const token = tokens[i++]!;
        terms++;
        let atom;
        if (token.startsWith('(')) {
          atom = group();
          i++;
          if (token === '(?=' || token === '(?!') continue;
        } else {
          if (['^', '$', '\\b', '\\B'].includes(token)) continue;
          const re = new RegExp(token, 'u');
          const matches = new Set(
            [...points].filter((n) => re.test(String.fromCodePoint(n))),
          );
          atom = {
            first: matches,
            chars: matches,
            empty: false,
            ambiguous: false,
            repeated: false,
          };
        }
        const q = /^[+*?{]/.test(tokens[i] ?? '') ? tokens[i++]! : '';
        nestedAlternatives = !q && atom.ambiguous;
        const unbounded = (!q && atom.repeated) || /^[+*]|,\}/.test(q);
        repeated = unbounded;
        if (unbounded && (atom.ambiguous || overlap(previous, atom.chars)))
          safe = false;
        const bounds = /^\{([0-9]+)(?:,([0-9]*))?\}/.exec(q);
        const fromZero = bounds !== null && Number(bounds[1]) === 0;
        const emptyRange =
          fromZero &&
          (bounds[2] === undefined ||
            (bounds[2] !== '' && Number(bounds[2]) === 0));
        const optional = atom.empty || /^[*?]/.test(q) || fromZero;
        if (!optional) previous.clear();
        if (unbounded) for (const n of atom.chars) previous.add(n);
        if (!emptyRange) {
          if (nullable) for (const n of atom.first) branch.add(n);
          for (const n of atom.chars) chars.add(n);
        }
        nullable &&= optional;
      }
      ambiguous ||= overlap(first, branch);
      for (const n of branch) first.add(n);
      empty ||= nullable;
      if (tokens[i] !== '|') break;
      terms += 2;
      i++;
    }
    return {
      first,
      chars,
      empty,
      ambiguous: ambiguous || (terms === 1 && nestedAlternatives),
      repeated: terms === 1 && repeated,
    };
  }
  group();
  return safe;
}
