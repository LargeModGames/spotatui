import { expect, test, type Page } from "@playwright/test";
import type { ClientMessage } from "../src/bindings/ClientMessage";
import type { ServerMessage } from "../src/bindings/ServerMessage";
import { hello, library, playing, stats } from "./fixtures";

/**
 * Opens the page and keeps both the socket, so a test can deliver late server
 * messages, and every client message the page sent over it.
 */
async function openLive(
  page: Page,
  messages: ServerMessage[],
): Promise<{
  deliver: (late: ServerMessage[]) => void;
  sent: ClientMessage[];
}> {
  let socket: { send: (data: string) => void } | null = null;
  const sent: ClientMessage[] = [];
  await page.routeWebSocket("**/ws", (ws) => {
    socket = ws;
    ws.onMessage((text) =>
      sent.push(JSON.parse(String(text)) as ClientMessage),
    );
    for (const message of messages) ws.send(JSON.stringify(message));
  });
  await page.goto("/#code=shot");
  return {
    deliver: (late: ServerMessage[]) => {
      for (const message of late) socket?.send(JSON.stringify(message));
    },
    sent,
  };
}

/** The Stats view over the canvas, opened the way the scenes open it. */
async function openStats(page: Page): Promise<{
  deliver: (late: ServerMessage[]) => void;
  sent: ClientMessage[];
}> {
  const live = await openLive(page, [hello, ...playing, ...library, ...stats]);
  await page.getByText("Set Fire to the Rain").first().waitFor();
  await page.keyboard.press("5");
  await page.getByText("THIS WEEK,").waitFor();
  return live;
}

/** The ask a period cycle sends over the socket, as the bindings shape it. */
const cycle = (forward: boolean): ClientMessage => ({
  type: "action",
  action: { CycleStatsPeriod: { forward } },
});

/** The period-cycle asks the page has sent so far, in order. */
const cycles = (sent: ClientMessage[]): ClientMessage[] =>
  sent.filter(
    (message) =>
      message.type === "action" &&
      typeof message.action === "object" &&
      "CycleStatsPeriod" in message.action,
  );

/** The stats fixture with `period` selected, at a revision above its own. */
const statsAt = (period: string, rev: number): ServerMessage => {
  const source = stats[0];
  if (source.kind !== "stats") throw new Error("stats fixture");
  return { ...source, rev, payload: { ...source.payload, period } };
};

/** Whether the keyboard focus is inside the period tablist; a missing tablist counts as inside. */
const focusInTabs = (page: Page): Promise<boolean> =>
  page.evaluate(() => {
    const box = document.querySelector('[role="tablist"][aria-label="Period"]');
    return box?.contains(document.activeElement) ?? true;
  });

test("the arrow keys on a period tab ask the server to cycle the ring, which stays put until it answers", async ({
  page,
}) => {
  const { sent } = await openStats(page);
  const tablist = page.getByRole("tablist", { name: "Period" });
  const selected = tablist.getByRole("tab", { name: "30 days" });
  await selected.focus();

  await page.keyboard.press("ArrowRight");
  await expect.poll(() => cycles(sent)).toEqual([cycle(true)]);

  await page.keyboard.press("ArrowLeft");
  await expect.poll(() => cycles(sent)).toEqual([cycle(true), cycle(false)]);

  // No server answer has arrived, so the ring, the selection and the keyboard
  // all stay on the tab the arrows were pressed on.
  await expect(selected).toBeFocused();
  await expect(selected).toHaveAttribute("aria-selected", "true");
  await expect(selected).toHaveAttribute("tabindex", "0");
  const next = tablist.getByRole("tab", { name: "This month" });
  await expect(next).toHaveAttribute("aria-selected", "false");
  await expect(next).toHaveAttribute("tabindex", "-1");
});

test("a period answer moves the selection, the tabindex and the keyboard to its tab", async ({
  page,
}) => {
  const { deliver } = await openStats(page);
  const tablist = page.getByRole("tablist", { name: "Period" });
  const selected = tablist.getByRole("tab", { name: "30 days" });
  await selected.focus();

  // The server comes back with the next period on the ring.
  deliver([statsAt("month", 3)]);
  const next = tablist.getByRole("tab", { name: "This month" });
  await expect(next).toHaveAttribute("aria-selected", "true");
  await expect(next).toHaveAttribute("tabindex", "0");
  await expect(next).toBeFocused();
  await expect(selected).toHaveAttribute("aria-selected", "false");
  await expect(selected).toHaveAttribute("tabindex", "-1");
});

test("a period answer leaves the keyboard alone after focus left the tablist", async ({
  page,
}) => {
  const { deliver } = await openStats(page);
  const tablist = page.getByRole("tablist", { name: "Period" });
  const selected = tablist.getByRole("tab", { name: "30 days" });
  await selected.focus();

  // The user tabs to another control while the ring still shows 30 days.
  await page.keyboard.press("Tab");
  await expect(selected).not.toBeFocused();
  await expect.poll(() => focusInTabs(page)).toBe(false);

  deliver([statsAt("month", 3)]);
  const next = tablist.getByRole("tab", { name: "This month" });
  await expect(next).toHaveAttribute("aria-selected", "true");
  await expect(next).toHaveAttribute("tabindex", "0");
  await expect(selected).toHaveAttribute("tabindex", "-1");
  await expect(next).not.toBeFocused();
  await expect.poll(() => focusInTabs(page)).toBe(false);
});
