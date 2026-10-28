// A web page as a mixer input: an offscreen BrowserWindow (transparent like the layers — a hidden
// opaque one stops painting) whose pictures go as raw BGRA
// frames to the TCP port the engine opened for that input (docs/api.md, "Renderer protocol").

import { BrowserWindow } from 'electron'
import { toStraightBGRA, type PixelFormat } from './bitmap'
import { FrameSink } from './frameSink'
import { frameBytes, paintRate } from './protocol'
import type { Format } from './types'

export class WebInput {
  readonly sink: FrameSink
  private win: BrowserWindow

  constructor(
    readonly slot: number,
    public url: string,
    port: number,
    host: string,
    private format: Format,
    private pixelFormat: PixelFormat,
    log: (text: string) => void,
  ) {
    this.sink = new FrameSink(frameBytes(format))
    this.sink.setTarget(host, port)
    const { width, height } = format
    this.win = new BrowserWindow({
      show: false,
      width,
      height,
      useContentSize: true,
      frame: false,
      transparent: true,
      backgroundColor: '#00000000',
      enableLargerThanScreen: true,
      webPreferences: {
        offscreen: { deviceScaleFactor: 1 },
        backgroundThrottling: false,
        contextIsolation: true,
        sandbox: true,
        nodeIntegration: false,
      },
    })
    this.win.setContentSize(width, height)
    this.win.webContents.setFrameRate(paintRate(format.fps))
    // Sound of web pages does not reach the mixer; keep the machine quiet.
    this.win.webContents.setAudioMuted(true)
    this.win.webContents.on('paint', (_e, _dirty, image) => {
      let img = image
      const size = img.getSize()
      if (size.width !== width || size.height !== height) img = img.resize({ width, height, quality: 'best' })
      const raw = img.toBitmap()
      if (raw.length !== frameBytes(this.format)) return
      toStraightBGRA(raw, this.pixelFormat, raw)
      // The mixer shows the page as it is: full alpha.
      for (let i = 3; i < raw.length; i += 4) raw[i] = 255
      this.sink.send(raw)
    })
    this.win.webContents.on('did-fail-load', (_e, code, desc, failedUrl) => log(`web input ${slot}: ${failedUrl} failed (${code} ${desc})`))
    this.win.webContents.on('render-process-gone', () => void this.load())
    void this.load()
  }

  private async load(): Promise<void> {
    try {
      await this.win.loadURL(this.url)
    } catch {
      // did-fail-load reports it
    }
    this.win.webContents.startPainting()
  }

  /** Same input, new page or new port (the engine restarted the input). */
  update(url: string, port: number, host: string): void {
    this.sink.setTarget(host, port)
    if (url !== this.url) {
      this.url = url
      void this.load()
    } else {
      this.win.webContents.invalidate()
    }
  }

  destroy(): void {
    this.sink.close()
    this.win.destroy()
  }
}
