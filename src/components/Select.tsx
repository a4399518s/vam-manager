import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import { Icon } from "./Icon";

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
  /** 选项的副标题（如文件路径），在菜单项下方以小字显示 */
  hint?: string;
}

interface SelectProps {
  value: string;
  options: SelectOption[];
  onChange: (value: string) => void;
  className?: string;
  leadIcon?: ReactNode;
  disabled?: boolean;
  ariaLabel?: string;
}

interface MenuPosition {
  left: number;
  top: number;
  minWidth: number;
  up: boolean;
}

const MENU_GAP = 6;

export function Select({
  value,
  options,
  onChange,
  className,
  leadIcon,
  disabled,
  ariaLabel,
}: SelectProps) {
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const [position, setPosition] = useState<MenuPosition | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const selected = options.find((option) => option.value === value);

  const place = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const menu = menuRef.current;
    const height = menu ? menu.offsetHeight : Math.min(options.length * 36 + 12, 340);
    const width = menu ? menu.offsetWidth : Math.max(rect.width, 160);
    const up = window.innerHeight - rect.bottom < height + 12 && rect.top > height + 12;
    const top = up ? rect.top - height - MENU_GAP : rect.bottom + MENU_GAP;
    const left = Math.max(8, Math.min(rect.left, window.innerWidth - width - 8));
    setPosition({ left, top, minWidth: rect.width, up });
  }, [options.length]);

  const openMenu = useCallback(() => {
    if (disabled) return;
    setActiveIndex(options.findIndex((option) => option.value === value));
    setOpen(true);
  }, [disabled, options, value]);

  const closeMenu = useCallback((refocus?: boolean) => {
    setOpen(false);
    setPosition(null);
    if (refocus) triggerRef.current?.focus();
  }, []);

  useEffect(() => {
    if (!open) return;
    place();
    menuRef.current?.focus();
    const onMouseDown = (event: MouseEvent) => {
      const target = event.target as Node;
      if (menuRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      closeMenu();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.stopPropagation();
      closeMenu(true);
    };
    const onDismiss = () => closeMenu();
    const onScroll = (event: Event) => {
      const target = event.target;
      if (target instanceof Node && menuRef.current?.contains(target)) return;
      closeMenu();
    };
    document.addEventListener("mousedown", onMouseDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("resize", onDismiss);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("blur", onDismiss);
    return () => {
      document.removeEventListener("mousedown", onMouseDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("resize", onDismiss);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("blur", onDismiss);
    };
  }, [open, place, closeMenu]);

  useLayoutEffect(() => {
    if (open) place();
  }, [open, place]);

  const moveActive = (direction: 1 | -1) => {
    if (options.length === 0) return;
    let index = activeIndex;
    for (let step = 0; step < options.length; step += 1) {
      index = (index + direction + options.length) % options.length;
      if (!options[index].disabled) {
        setActiveIndex(index);
        return;
      }
    }
  };

  const choose = (option: SelectOption) => {
    if (option.disabled) return;
    onChange(option.value);
    closeMenu(true);
  };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className={`ui-select ${className ?? ""} ${open ? "open" : ""}`}
        disabled={disabled}
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        onClick={() => (open ? closeMenu() : openMenu())}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            openMenu();
          }
        }}
      >
        {leadIcon && <span className="ui-select-lead">{leadIcon}</span>}
        <span className="ui-select-label">{selected?.label ?? ""}</span>
        <Icon name="chevron-down" size={14} className="ui-select-caret" />
      </button>
      {open &&
        createPortal(
          <div
            ref={menuRef}
            className="ui-select-menu"
            role="listbox"
            tabIndex={-1}
            aria-activedescendant={activeIndex >= 0 ? `ui-select-option-${activeIndex}` : undefined}
            style={{
              left: position?.left,
              top: position?.top,
              minWidth: position?.minWidth,
              visibility: position ? "visible" : "hidden",
            }}
            onKeyDown={(event) => {
              if (event.key === "ArrowDown") {
                event.preventDefault();
                moveActive(1);
              } else if (event.key === "ArrowUp") {
                event.preventDefault();
                moveActive(-1);
              } else if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                if (activeIndex >= 0) choose(options[activeIndex]);
              } else if (event.key === "Tab") {
                closeMenu();
              }
            }}
          >
            {options.map((option, index) => (
              <button
                key={option.value}
                id={`ui-select-option-${index}`}
                type="button"
                role="option"
                aria-selected={option.value === value}
                className={`ui-select-item ${index === activeIndex ? "active" : ""} ${
                  option.value === value ? "selected" : ""
                } ${option.hint ? "has-hint" : ""}`}
                disabled={option.disabled}
                onMouseEnter={() => setActiveIndex(index)}
                onClick={() => choose(option)}
              >
                <span className="ui-select-item-label">{option.label}</span>
                {option.hint && <span className="ui-select-item-hint">{option.hint}</span>}
                {option.value === value && <Icon name="check" size={14} className="ui-select-check" />}
              </button>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}
