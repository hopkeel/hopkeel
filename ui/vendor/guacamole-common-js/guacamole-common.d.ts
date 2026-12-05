// Hopkeel's hand-written types for the parts of guacamole-common-js 1.6.0 the app uses (the release ships none).
// Only what ui/src/features/remote/ touches is declared; widen it here when the app needs more.

declare namespace Guacamole {
  class Status {
    constructor(code: number, message?: string);
    code: number;
    message?: string;
    isError(): boolean;
  }

  class Tunnel {
    constructor();
    state: number;
    uuid: string | null;
    receiveTimeout: number;
    unstableThreshold: number;
    connect(data?: string): void;
    disconnect(): void;
    sendMessage(...elements: unknown[]): void;
    setState(state: number): void;
    isConnected(): boolean;
    oninstruction: ((opcode: string, args: string[]) => void) | null;
    onerror: ((status: Status) => void) | null;
    onstatechange: ((state: number) => void) | null;
    static readonly State: { readonly CONNECTING: 0; readonly OPEN: 1; readonly CLOSED: 2; readonly UNSTABLE: 3 };
  }

  class Parser {
    constructor();
    receive(packet: string, isBuffer?: boolean): void;
    oninstruction: ((opcode: string, args: string[]) => void) | null;
    static toInstruction(elements: ArrayLike<unknown>): string;
  }

  class Layer {
    width: number;
    height: number;
  }

  class Display {
    getElement(): HTMLElement;
    getWidth(): number;
    getHeight(): number;
    scale(scale: number): void;
    getScale(): number;
    showCursor(shown: boolean): void;
    getDefaultLayer(): Layer;
    onresize: ((width: number, height: number) => void) | null;
  }

  class InputStream {
    index: number;
    onblob: ((data64: string) => void) | null;
    onend: (() => void) | null;
    sendAck(message: string, code: number): void;
  }

  class OutputStream {
    index: number;
  }

  class StringReader {
    constructor(stream: InputStream);
    ontext: ((text: string) => void) | null;
    onend: (() => void) | null;
  }

  class StringWriter {
    constructor(stream: OutputStream);
    sendText(text: string): void;
    sendEnd(): void;
  }

  class AudioPlayer {
    sync(): void;
    static getInstance(stream: InputStream, mimetype: string): AudioPlayer | null;
  }

  class Client {
    constructor(tunnel: Tunnel);
    connect(data?: string): void;
    disconnect(): void;
    getDisplay(): Display;
    sendSize(width: number, height: number): void;
    sendKeyEvent(pressed: 0 | 1 | boolean, keysym: number): void;
    sendMouseState(state: Mouse.State, applyDisplayScale?: boolean): void;
    sendTouchState(state: unknown, applyDisplayScale?: boolean): void;
    createClipboardStream(mimetype: string): OutputStream;
    onstatechange: ((state: number) => void) | null;
    onerror: ((status: Status) => void) | null;
    onclipboard: ((stream: InputStream, mimetype: string) => void) | null;
    /** The server asks for connection parameters (`required`), such as a user name and password. */
    onrequired: ((parameters: string[]) => void) | null;
    onaudio: ((stream: InputStream, mimetype: string) => AudioPlayer | null) | null;
    onsync: ((timestamp: number, frames: number) => void) | null;
    static readonly State: {
      readonly IDLE: 0;
      readonly CONNECTING: 1;
      readonly WAITING: 2;
      readonly CONNECTED: 3;
      readonly DISCONNECTING: 4;
      readonly DISCONNECTED: 5;
    };
  }

  class Keyboard {
    constructor(element?: Element | Document);
    onkeydown: ((keysym: number) => boolean | void) | null;
    onkeyup: ((keysym: number) => void) | null;
    reset(): void;
    listenTo(element: Element | Document): void;
  }

  namespace Mouse {
    class State {
      constructor(template?: Partial<State>);
      x: number;
      y: number;
      left: boolean;
      middle: boolean;
      right: boolean;
      up: boolean;
      down: boolean;
    }
    class Event {
      type: string;
      state: State;
    }
    class Touchpad {
      constructor(element: Element);
      onEach(types: readonly string[], listener: (e: Event) => void): void;
    }
    class Touchscreen {
      constructor(element: Element);
      onEach(types: readonly string[], listener: (e: Event) => void): void;
    }
  }
  class Mouse {
    constructor(element: Element);
    onEach(types: readonly string[], listener: (e: Mouse.Event) => void): void;
    currentState: Mouse.State;
  }
}

// The namespace itself is the default export, so importers get its classes as values and as types.
export default Guacamole;
