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
  let classStart = -1;
  let inClass = false;
  const escapes =
    /\\(?:u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|(.))|\[\^?|\]|&&|---?/gsu;
  for (const match of pattern.matchAll(escapes)) {
    const [token, escape] = match;
    if (token.startsWith('[')) {
      if (inClass) return false;
      inClass = true;
      classStart = match.index + token.length;
    } else if (token === ']') {
      if (!inClass) return false;
      inClass = false;
    } else if (
      inClass &&
      (token === '&&' ||
        token === '---' ||
        (token === '--' && match.index !== classStart))
    )
      return false;
    else if (/^\\u[dD][89a-fA-F]/u.test(token)) return false;
    else if (
      escape &&
      !'bBdDfnrsStvwW^$\\.*+?()[]{}|/'.includes(escape) &&
      !(escape === '-' && inClass)
    )
      return false;
  }
  const atoms = /\\.|\[(?:\\.|[^\]\\])*\]/gu;
  for (const [atom] of pattern.matchAll(atoms))
    if (atom === '[]' || atom === '[^]') return false;
  const syntax = pattern.replace(atoms, 'x');
  // A repeated group may contain unbounded repeats only if its maximum is 0 or 1.
  const groups = [false];
  let closed = false;
  let quantified = false;
  const tokens = /\(\?[:=!]?|(?:[*+?]|\{([0-9]+)(,[0-9]*)?\})\??|./gsu;
  for (const [token, min, range] of syntax.matchAll(tokens)) {
    const repeat = '*+?{'.includes(token[0]);
    if (token === '(?') return false;
    if (token.startsWith('(')) groups.push(false);
    else if (token === ')') {
      closed = groups.pop()!;
      groups[groups.length - 1] ||= closed;
    } else if (repeat) {
      if (quantified || token === '{') return false;
      const upper = range === undefined ? min : range.slice(1);
      const max = token[0] === '?' ? 1 : upper ? Number(upper) : Infinity;
      if (Number(min) > 65535 || Number(upper) > 65535 || (closed && max > 1))
        return false;
      groups[groups.length - 1] ||= max === Infinity;
    }
    if (token !== ')') closed = false;
    quantified = repeat;
  }
  return safeRepeats(pattern);
}

// The input has already passed the bounded syntax check. Test character
// classes only against single code points at interval boundaries.
function safeRepeats(pattern: string) {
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
  const tokens =
    pattern.match(
      /\\(?:u[\da-fA-F]{4}|x[\da-fA-F]{2}|.)|\[(?:\\.|[^\]\\])*\]|\(\?[:!=]|(?:[+*?]|\{\d+(?:,\d*)?\})\??|./gsu,
    ) ?? [];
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
