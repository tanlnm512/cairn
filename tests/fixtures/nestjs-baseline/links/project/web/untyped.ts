// @ts-nocheck
import { Gadget, Widget } from "./widgets";

export function drawUndeclared(shape) {
  return shape.render();
}

export function drawAny(shape: any): string {
  return shape.render();
}

export function spinUnknown(shape: unknown): string {
  return shape.spin();
}

export function drawParameter<T>(shape: T): string {
  return shape.render();
}

export function spinBounded<T extends Gadget>(shape: T): string {
  return shape.spin();
}

export function drawInline(shape: { render(): string }): string {
  return shape.render();
}

export function drawEither(shape: Widget | Gadget): string {
  return shape.render();
}

export function spinInferred(): string {
  const shape = pickGadget();
  return shape.spin();
}

export function pickGadget() {
  return new Gadget();
}
