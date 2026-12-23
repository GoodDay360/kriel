import type { JSX } from "solid-js";
export interface LinkProps { href: string; class?: string; children: JSX.Element; "aria-current"?: "page" | undefined; title?: string; onClick?: (e: MouseEvent) => void; style?: JSX.CSSProperties }
import { handleLinkClick } from "../lib/location";

export function Link(props: LinkProps): JSX.Element {
  return (
    <a
      href={props.href}
      class={props.class}
      aria-current={props["aria-current"]}
      title={props.title}
      style={props.style}
      onClick={(e) => {
        props.onClick?.(e);
        handleLinkClick(e, props.href);
      }}
    >
      {props.children}
    </a>
  );
}
