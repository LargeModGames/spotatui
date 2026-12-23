import shader from "./backdrop.wgsl?raw";
import {
  drawingSize,
  FADE_SECONDS,
  fadeStep,
  restingFlow,
  stepFlow,
} from "./backdropModel";
import { SAMPLE_SIZE } from "./coverPalette";
import { STALE_MS } from "./visualizerModel";

// TypeScript's DOM library has the WebGPU interfaces without these flags.
declare const GPUShaderStage: { FRAGMENT: number };
declare const GPUBufferUsage: { UNIFORM: number; COPY_DST: number };
declare const GPUTextureUsage: {
  COPY_DST: number;
  TEXTURE_BINDING: number;
  RENDER_ATTACHMENT: number;
};

/** The movement is slow, so half the refresh rate of most displays is enough. */
const FRAME_MS = 1000 / 30;
/** A display refresh this much early still counts as on time. */
const EARLY_MS = 4;
const LONGEST_STEP = 0.1;
/** The blended cover keeps more than 8 bits, or small steps of a fade would be lost. */
const BLEND_FORMAT: GPUTextureFormat = "rgba16float";
const UNIFORM_BYTES = 16;
/** After this many lost devices the page keeps to the still backdrop. */
const MOST_LOSSES = 3;

/** Draws every backdrop of the page with one device and one clock. */
export class BackdropRenderer {
  readonly device: GPUDevice;
  readonly format: GPUTextureFormat;
  readonly layout: GPUBindGroupLayout;
  readonly sampler: GPUSampler;
  readonly settle: GPURenderPipeline;
  readonly flow: GPURenderPipeline;
  private readonly surfaces = new Set<BackdropSurface>();
  private readonly motion = restingFlow();
  private moving = false;
  private bass = 0;
  private heardAt = -Infinity;
  private request = 0;
  private last: number | null = null;

  private constructor(
    device: GPUDevice,
    format: GPUTextureFormat,
    layout: GPUBindGroupLayout,
    settle: GPURenderPipeline,
    flow: GPURenderPipeline,
  ) {
    this.device = device;
    this.format = format;
    this.layout = layout;
    this.settle = settle;
    this.flow = flow;
    this.sampler = device.createSampler({
      addressModeU: "mirror-repeat",
      addressModeV: "mirror-repeat",
      magFilter: "linear",
      minFilter: "linear",
    });
  }

  /** Null without a hardware WebGPU adapter: a software one would cost more than the backdrop is worth. */
  static async create(gpu: GPU | undefined): Promise<BackdropRenderer | null> {
    const adapter = await gpu?.requestAdapter({ powerPreference: "low-power" });
    if (!gpu || !adapter || adapter.info.isFallbackAdapter) return null;
    const device = await adapter.requestDevice();
    const format = gpu.getPreferredCanvasFormat();
    const module = device.createShaderModule({ code: shader });
    const layout = device.createBindGroupLayout({
      entries: [
        { binding: 0, visibility: GPUShaderStage.FRAGMENT, buffer: {} },
        { binding: 1, visibility: GPUShaderStage.FRAGMENT, texture: {} },
        { binding: 2, visibility: GPUShaderStage.FRAGMENT, sampler: {} },
      ],
    });
    const pipeline = (entryPoint: string, target: GPUColorTargetState) =>
      device.createRenderPipelineAsync({
        layout: device.createPipelineLayout({ bindGroupLayouts: [layout] }),
        vertex: { module, entryPoint: "fill" },
        fragment: { module, entryPoint, targets: [target] },
      });
    const step: GPUBlendComponent = {
      srcFactor: "constant",
      dstFactor: "one-minus-constant",
    };
    const [settle, flow] = await Promise.all([
      pipeline("settle", {
        format: BLEND_FORMAT,
        blend: { color: step, alpha: step },
      }),
      pipeline("flow", { format }),
    ]);
    return new BackdropRenderer(device, format, layout, settle, flow);
  }

  attach(canvas: HTMLCanvasElement): BackdropSurface | null {
    const context = canvas.getContext("webgpu") as GPUCanvasContext | null;
    if (!context) return null;
    context.configure({
      device: this.device,
      format: this.format,
      alphaMode: "opaque",
    });
    const surface = new BackdropSurface(this, context);
    this.surfaces.add(surface);
    return surface;
  }

  detach(surface: BackdropSurface): void {
    this.surfaces.delete(surface);
    surface.destroy();
  }

  /** Whether the backdrops move; they come to rest slowly. */
  move(moving: boolean): void {
    this.moving = moving;
    this.wake();
  }

  /** The bass of the newest visualizer frame, 0 to 1. */
  hear(bass: number, at: number): void {
    this.bass = bass;
    this.heardAt = at;
  }

  /** Runs the clock until every visible backdrop is at rest. */
  wake(): void {
    if (this.request === 0)
      this.request = requestAnimationFrame((now) => this.tick(now));
  }

  /** Draws one surface at once, `seconds` further in its fade: a resized canvas is blank until then. */
  redraw(surface: BackdropSurface, seconds = 0): void {
    const encoder = this.device.createCommandEncoder();
    surface.draw(encoder, this.motion.phase, this.motion.pulse, seconds);
    this.device.queue.submit([encoder.finish()]);
  }

  private tick(now: number): void {
    this.request = 0;
    if (this.last !== null && now - this.last < FRAME_MS - EARLY_MS)
      return this.wake();
    const seconds =
      this.last === null
        ? FRAME_MS / 1000
        : Math.min((now - this.last) / 1000, LONGEST_STEP);
    this.last = now;
    const visible = [...this.surfaces].filter((surface) => surface.visible);
    const bass = now - this.heardAt < STALE_MS ? this.bass : 0;
    if (visible.length > 0) stepFlow(this.motion, this.moving, bass, seconds);
    const { phase, pulse, speed } = this.motion;
    const due = visible.filter((surface) => speed > 0 || surface.fading);
    if (due.length === 0) {
      this.last = null;
      return;
    }
    const encoder = this.device.createCommandEncoder();
    due.forEach((surface) => surface.draw(encoder, phase, pulse, seconds));
    this.device.queue.submit([encoder.finish()]);
    this.wake();
  }
}

/** One canvas: the cover it shows, and the cover it fades to. */
export class BackdropSurface {
  visible = false;
  private readonly renderer: BackdropRenderer;
  private readonly context: GPUCanvasContext;
  private readonly scene: GPUBuffer;
  private readonly next: GPUTexture;
  private readonly shown: GPUTexture;
  private readonly nextGroup: GPUBindGroup;
  private readonly shownGroup: GPUBindGroup;
  /** How far the fade is, 0 to 1. */
  private fade = 1;
  private empty = true;

  constructor(renderer: BackdropRenderer, context: GPUCanvasContext) {
    this.renderer = renderer;
    this.context = context;
    const { device, layout, sampler } = renderer;
    this.scene = device.createBuffer({
      size: UNIFORM_BYTES,
      usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
    });
    const texture = (format: GPUTextureFormat, usage: number) =>
      device.createTexture({
        size: [SAMPLE_SIZE, SAMPLE_SIZE],
        format,
        usage: GPUTextureUsage.TEXTURE_BINDING | usage,
      });
    this.next = texture("rgba8unorm-srgb", GPUTextureUsage.COPY_DST);
    this.shown = texture(BLEND_FORMAT, GPUTextureUsage.RENDER_ATTACHMENT);
    const group = (art: GPUTexture) =>
      device.createBindGroup({
        layout,
        entries: [
          { binding: 0, resource: { buffer: this.scene } },
          { binding: 1, resource: art.createView() },
          { binding: 2, resource: sampler },
        ],
      });
    this.nextGroup = group(this.next);
    this.shownGroup = group(this.shown);
  }

  get fading(): boolean {
    return this.fade < 1;
  }

  /** Fades to the softened cover `pixels`; the first one, one out of sight and an `instant` one need no fade. */
  show(pixels: Uint8ClampedArray<ArrayBuffer>, instant: boolean): void {
    this.renderer.device.queue.writeTexture(
      { texture: this.next },
      pixels,
      { bytesPerRow: SAMPLE_SIZE * 4 },
      [SAMPLE_SIZE, SAMPLE_SIZE],
    );
    this.fade = 0;
    if (this.empty || instant || !this.visible) {
      this.empty = false;
      this.renderer.redraw(this, FADE_SECONDS);
    } else this.renderer.wake();
  }

  /** Fits the drawing to a box of CSS pixels. */
  resize(width: number, height: number): void {
    const { canvas } = this.context;
    const [w, h] = drawingSize(width, height);
    if (canvas.width === w && canvas.height === h) return;
    canvas.width = w;
    canvas.height = h;
    this.renderer.redraw(this);
  }

  see(visible: boolean): void {
    if (this.visible === visible) return;
    this.visible = visible;
    if (visible) this.renderer.wake();
    else if (this.fading) this.renderer.redraw(this, FADE_SECONDS);
  }

  draw(
    encoder: GPUCommandEncoder,
    phase: number,
    pulse: number,
    seconds: number,
  ): void {
    if (this.fading && seconds > 0) {
      const after = this.fade + seconds / FADE_SECONDS;
      this.settle(encoder, fadeStep(this.fade, after));
      this.fade = after;
    }
    const { width, height } = this.context.canvas;
    const short = Math.min(width, height);
    this.renderer.device.queue.writeBuffer(
      this.scene,
      0,
      new Float32Array([width / short, height / short, phase, pulse]),
    );
    const pass = encoder.beginRenderPass({
      colorAttachments: [
        {
          view: this.context.getCurrentTexture().createView(),
          loadOp: "clear",
          storeOp: "store",
        },
      ],
    });
    pass.setPipeline(this.renderer.flow);
    pass.setBindGroup(0, this.shownGroup);
    pass.draw(3);
    pass.end();
  }

  destroy(): void {
    this.context.unconfigure();
    this.scene.destroy();
    this.next.destroy();
    this.shown.destroy();
  }

  /** Blends `part` of the next cover over the shown one, so a fade can start from any mix. */
  private settle(encoder: GPUCommandEncoder, part: number): void {
    const pass = encoder.beginRenderPass({
      colorAttachments: [
        { view: this.shown.createView(), loadOp: "load", storeOp: "store" },
      ],
    });
    pass.setPipeline(this.renderer.settle);
    pass.setBindGroup(0, this.nextGroup);
    pass.setBlendConstant([part, part, part, part]);
    pass.draw(3);
    pass.end();
  }
}

/** Undefined until the first ask is answered, null where the still backdrop has to do. */
let renderer: BackdropRenderer | null | undefined;
let asked = false;
let losses = 0;
const listeners = new Set<() => void>();

function answer(next: BackdropRenderer | null | undefined): void {
  renderer = next;
  listeners.forEach((listener) => listener());
}

async function ask(): Promise<void> {
  asked = true;
  const made = await BackdropRenderer.create(navigator.gpu).catch(
    (error: unknown) => {
      console.warn("No WebGPU backdrop:", error);
      return null;
    },
  );
  answer(made);
  if (!made) return;
  // A driver update or a sleep takes the device away; the surfaces start again on a new one.
  await made.device.lost;
  losses += 1;
  if (losses >= MOST_LOSSES) return answer(null);
  answer(undefined);
  await ask();
}

/** Asks for the renderer at the first use, so a page without a backdrop opens no GPU device. */
export function watchRenderer(listener: () => void): () => void {
  listeners.add(listener);
  if (!asked) void ask();
  return () => listeners.delete(listener);
}

export const readRenderer = () => renderer;
