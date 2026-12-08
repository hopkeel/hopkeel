import { create } from "zustand";
import { IS_MAC } from "../../app/platform";

/** Where the tour is: 0 the welcome, 1..STEPS.length a step, STEPS.length + 1 "You're set"; null when closed. */
export const useTour = create<{ step: number | null }>(() => ({ step: null }));

/** After first setup: the welcome ("Your vault is ready"). From the palette ("tour"): straight to the first step. */
export const startTour = (welcome: boolean) => useTour.setState({ step: welcome ? 0 : 1 });
export const closeTour = () => useTour.setState({ step: null });

/** Board FirstRunTour's six steps; `at` finds the element each one points at (no element: the card sits centred). */
export const STEPS: readonly { title: string; text: string; at: string }[] = [
  {
    title: "Your vault",
    text: "Everything you save lives here: hosts, keys and passwords, encrypted on this computer. Team vaults you join show up in this menu too.",
    at: '[data-tour="vault"]',
  },
  {
    title: "Add your hosts",
    text: "Add a host by hand, or Import the ones already in your SSH config. Folders keep them tidy.",
    at: '[data-tour="hosts-actions"]',
  },
  {
    title: "Connect from anywhere",
    text: `Press ${IS_MAC ? "⌘K" : "Ctrl+K"} and type a host's name to connect. It finds commands and settings too.`,
    at: '[data-tour="palette"]',
  },
  {
    title: "Keys and passwords",
    text: "Your SSH keys, identities and saved passwords. Set them up once and every host can use them.",
    at: '[data-tab="tool:keychain"]',
  },
  {
    title: "Your other devices",
    text: "Give this vault a git repo to back it up. On another computer, choose “I already use Hopkeel” and approve it from this one.",
    at: '[data-tour="settings"]',
  },
  {
    title: "Work with a team",
    text: "Add a team vault to share hosts with your team, or join one with an invite code from its admin.",
    at: '[data-tour="team"]',
  },
];
