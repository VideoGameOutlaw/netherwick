import { test, expect } from '@playwright/test';

async function ready(page) {
  await page.goto('./');
  await expect(page.locator('body[data-ready="true"]')).toBeVisible();
}

async function canvasInk(page) {
  return page.evaluate(() => {
    const c = document.getElementById('nfa');
    const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
    let n = 0;
    for (let i = 0; i < d.length; i += 4) if (d[i] < 200) n++;
    return n;
  });
}

test('highlights matches and lists groups', async ({ page }) => {
  await ready(page);
  await expect(page.locator('#highlight mark')).toHaveCount(2);
  await expect(page.getByRole('list').first()).toContainText('1: "ana"');
  await page.getByLabel('Pattern').fill('\\b\\w{2}\\b');
  await expect(page.locator('#highlight mark')).toHaveCount(2);
  await expect(page.locator('#highlight mark').first()).toHaveText('or');
});

test('shows parse errors with a caret', async ({ page }) => {
  await ready(page);
  await page.getByLabel('Pattern').fill('ab(cd');
  const alert = page.getByRole('alert');
  await expect(alert).toBeVisible();
  await expect(alert).toContainText('unclosed group');
  await expect(alert).toContainText('  ^');
});

test('steps through Pike VM threads and draws the NFA', async ({ page }) => {
  await ready(page);
  await page.getByLabel('Pattern').fill('a+b');
  await page.getByLabel('Text').fill('xaab');
  await expect(page.locator('#stepinfo')).toContainText('step 1/');
  await page.getByRole('button', { name: 'Next step' }).click();
  await page.getByRole('button', { name: 'Next step' }).click();
  await expect(page.locator('#stepinfo')).toContainText('offset 2');
  await expect(page.locator('.thread').first()).toBeVisible();
  await page.getByRole('button', { name: 'Next step' }).click();
  await page.getByRole('button', { name: 'Next step' }).click();
  await expect(page.locator('#stepinfo')).toContainText('best match so far 1..4');
  expect(await canvasInk(page)).toBeGreaterThan(200);
  await expect(page.locator('#strategy')).toContainText('core');
});

test('fits a 375 px screen', async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 812 });
  await ready(page);
  for (const pattern of ['(\\w+)@(\\w+)\\.com', '(a|ab)(c|bcd)(d*)', 'foo|bar']) {
    await page.getByLabel('Pattern').fill(pattern);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(overflow).toBeLessThanOrEqual(0);
    expect(await canvasInk(page)).toBeGreaterThan(100);
  }
  const box = await page.getByRole('slider', { name: 'Step' }).boundingBox();
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(375);
  await page.addStyleTag({ content: '*{font-family: Verdana !important}' });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow).toBeLessThanOrEqual(0);
  await page.screenshot({ path: 'test-results/mobile.png', fullPage: true });
});
