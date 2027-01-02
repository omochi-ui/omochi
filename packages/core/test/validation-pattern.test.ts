import assert from 'node:assert/strict';
import { test } from '../src/testing.js';
import { validCheckPattern } from '../src/validation-pattern.js';

test('class delimiters respect escapes, negation and literal punctuation', () => {
  for (const pattern of [
    String.raw`^\[[^\]]+\]$`,
    String.raw`[\[\]\\][+*?(){}]`,
    String.raw`[\x5b\u005d\-]`,
    '[--z]',
    '[😀-🙏]',
    '[a][b][c]',
  ])
    assert.equal(validCheckPattern(pattern), true, pattern);
  for (const pattern of ['[]', '[^]', '[[]', '[a&&b]', '[---]', '[a--b]'])
    assert.equal(validCheckPattern(pattern), false, pattern);
});

test('repeat checks use entire classes and fixed-width escapes as atoms', () => {
  for (const pattern of [
    String.raw`(?:[+]\x41){2,4}?`,
    String.raw`[\d]+[a-z]+`,
    '([a-z]+){0,1}',
  ])
    assert.equal(validCheckPattern(pattern), true, pattern);
  for (const pattern of [
    String.raw`[\x41]+\u0041+`,
    '[a-z]+[b-d]*',
    '([a-z]+){2}',
    '[a]{65536}',
  ])
    assert.equal(validCheckPattern(pattern), false, pattern);
});
