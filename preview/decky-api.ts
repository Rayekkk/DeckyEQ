// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
/** Browser-only adapter for the shared ui.tsx (toasts); index.tsx's RPCs are mocked by each test that loads it. */
export const toaster = { toast: ({ title, body }: { title: string; body: string }) => console.info(`[toast] ${title}: ${body}`) };
