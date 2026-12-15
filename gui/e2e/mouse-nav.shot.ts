import { expect, test, type Page } from "@playwright/test";
import type { ServerMessage } from "../src/bindings/ServerMessage";
import { announcement, hello, library, playing, stats } from "./fixtures";

/**
 * Presses and releases one mouse button on the page, and returns whether the
 * page stopped the mousedown and the mouseup. Playwright's mouse has no side
 * buttons, so the events are dispatched by hand.
 */
const click = (page: Page, button: number): Promise<boolean[]> =>
  page.evaluate(
    (button) =>
      ["mousedown", "mouseup"].map((type) => {
        const event = new MouseEvent(type, {
          button,
          bubbles: true,
          cancelable: true,
        });
        document.body.dispatchEvent(event);
        return event.defaultPrevented;
      }),
    button,
  );

test("the mouse back and forward buttons walk the page history and stop the browser's own", async ({
  page,
}) => {
  await page.routeWebSocket("**/ws", (ws) => {
    for (const message of [hello, ...playing, ...library, ...stats])
      ws.send(JSON.stringify(message));
  });
  await page.goto("/#code=shot");
  await page.getByText("Set Fire to the Rain").first().waitFor();
  await page.keyboard.press("5");
  const statsPage = page.getByText("THIS WEEK,");
  await statsPage.waitFor();
  const forward = page.getByRole("button", { name: "Go forward", exact: true });
  await expect(forward).toBeDisabled();

  // Button 3 is Back: it leaves Stats, and the forward arrow comes alive.
  expect(await click(page, 3)).toEqual([true, true]);
  await expect(statsPage).toBeHidden();
  await expect(forward).toBeEnabled();

  // Button 4 is Forward: Stats comes back, and there is nothing left ahead.
  expect(await click(page, 4)).toEqual([true, true]);
  await expect(statsPage).toBeVisible();
  await expect(forward).toBeDisabled();
});

test("the mouse back and forward buttons leave the page under an open announcement alone", async ({
  page,
}) => {
  let socket: { send: (data: string) => void } | null = null;
  const deliver = (message: ServerMessage) =>
    socket?.send(JSON.stringify(message));
  await page.routeWebSocket("**/ws", (ws) => {
    socket = ws;
    for (const message of [hello, ...playing, ...library, ...stats])
      deliver(message);
  });
  await page.goto("/#code=shot");
  await page.getByText("Set Fire to the Rain").first().waitFor();
  await page.keyboard.press("5");
  const statsPage = page.getByText("THIS WEEK,");
  await statsPage.waitFor();
  deliver(announcement("info", "spotatui 1.0 is out."));
  const dialog = page.getByRole("dialog", { name: "Spotify login change" });
  await dialog.waitFor();
  const gotIt = dialog.getByRole("button", { name: "Got it" });
  await expect(gotIt).toBeFocused();

  // Neither button is stopped or moves the page, and the dialog keeps the keyboard.
  expect(await click(page, 3)).toEqual([false, false]);
  expect(await click(page, 4)).toEqual([false, false]);
  await expect(statsPage).toBeVisible();
  await expect(gotIt).toBeFocused();
});

test("the mouse back and forward buttons leave the page under the sidebar's playlist dialog alone", async ({
  page,
}) => {
  await page.routeWebSocket("**/ws", (ws) => {
    for (const message of [hello, ...playing, ...library, ...stats])
      ws.send(JSON.stringify(message));
  });
  await page.goto("/#code=shot");
  await page.getByText("Set Fire to the Rain").first().waitFor();
  await page.keyboard.press("5");
  const statsPage = page.getByText("THIS WEEK,");
  await statsPage.waitFor();
  await page
    .getByRole("navigation", { name: "Your Library" })
    .getByRole("button", { name: "Create playlist" })
    .click();
  const dialog = page.getByRole("dialog", { name: "Create playlist" });
  await dialog.waitFor();
  const name = dialog.getByRole("textbox");
  await expect(name).toBeFocused();

  // The dialog is the sidebar's, not Shell's, and it still keeps the page and the keyboard.
  expect(await click(page, 3)).toEqual([false, false]);
  expect(await click(page, 4)).toEqual([false, false]);
  await expect(statsPage).toBeVisible();
  await expect(name).toBeFocused();
});
