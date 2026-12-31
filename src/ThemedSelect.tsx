import { useEffect, useMemo, useRef, useState } from 'react';
import { Check, ChevronDown } from 'lucide-react';

export type SelectOption = {
  value: string;
  label: string;
  desc?: string;
  badge?: string;
};

export function ThemedSelect({
  value,
  onChange,
  options,
  ariaLabel,
  disabled = false,
  compact = false,
  searchable = false,
  searchPlaceholder = 'Search…',
}: {
  value: string;
  onChange: (value: string) => void;
  options: SelectOption[];
  ariaLabel?: string;
  disabled?: boolean;
  compact?: boolean;
  searchable?: boolean;
  searchPlaceholder?: string;
}) {
  const [open, setOpen] = useState(false);
  const [openUp, setOpenUp] = useState(false);
  const [query, setQuery] = useState('');
  const [hiIndex, setHiIndex] = useState(0);
  const wrapRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const selected = useMemo(
    () => options.find((o) => o.value === value) || options[0],
    [options, value],
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return options;
    return options.filter(
      (o) =>
        o.label.toLowerCase().includes(q) ||
        (o.badge && o.badge.toLowerCase().includes(q)) ||
        (o.desc && o.desc.toLowerCase().includes(q)),
    );
  }, [options, query]);

  useEffect(() => {
    if (!open) return;
    const onDocDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener('mousedown', onDocDown);
    return () => document.removeEventListener('mousedown', onDocDown);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const active = listRef.current?.querySelector<HTMLElement>('.mg-select-option.highlighted');
    active?.scrollIntoView({ block: 'nearest' });
  }, [hiIndex, open]);

  const openMenu = () => {
    if (disabled) return;
    const rect = triggerRef.current?.getBoundingClientRect();
    if (rect) {
      const spaceBelow = window.innerHeight - rect.bottom;
      setOpenUp(spaceBelow < 240 && rect.top > spaceBelow);
    }
    setQuery('');
    const idx = Math.max(
      0,
      options.findIndex((o) => o.value === value),
    );
    setHiIndex(idx);
    setOpen(true);
    if (searchable) {
      setTimeout(() => searchRef.current?.focus(), 30);
    }
  };

  const choose = (val: string) => {
    setOpen(false);
    if (val !== value) onChange(val);
    triggerRef.current?.focus();
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (disabled) return;
    if (!open) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp' || e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        openMenu();
      }
      return;
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      setOpen(false);
      triggerRef.current?.focus();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      setHiIndex((i) => (filtered.length ? (i + 1) % filtered.length : 0));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setHiIndex((i) => (filtered.length ? (i - 1 + filtered.length) % filtered.length : 0));
    } else if (e.key === 'Home') {
      e.preventDefault();
      setHiIndex(0);
    } else if (e.key === 'End') {
      e.preventDefault();
      setHiIndex(Math.max(0, filtered.length - 1));
    } else if (e.key === 'Enter' && filtered[hiIndex]) {
      e.preventDefault();
      choose(filtered[hiIndex].value);
    }
  };

  return (
    <div
      ref={wrapRef}
      className={`mg-select ${compact ? 'compact' : ''} ${open ? 'open' : ''} ${openUp ? 'open-up' : ''}`}
      onKeyDown={handleKeyDown}
    >
      <button
        ref={triggerRef}
        type="button"
        className="mg-select-trigger"
        role="combobox"
        aria-label={ariaLabel}
        aria-expanded={open}
        aria-haspopup="listbox"
        disabled={disabled}
        onClick={() => (open ? setOpen(false) : openMenu())}
      >
        <span className="mg-select-value">
          {selected?.badge && <span className="mg-select-badge">{selected.badge}</span>}
          <span className="mg-select-label">{selected?.label || ''}</span>
        </span>
        <ChevronDown size={14} className="mg-select-chevron" />
      </button>

      {open && (
        <div className="mg-select-menu" role="listbox" aria-label={ariaLabel}>
          {searchable && (
            <div className="mg-select-search-wrap">
              <input
                ref={searchRef}
                type="search"
                className="mg-select-search"
                value={query}
                placeholder={searchPlaceholder}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setHiIndex(0);
                }}
              />
            </div>
          )}
          <div ref={listRef} className="mg-select-list">
            {filtered.length === 0 ? (
              <div className="mg-select-empty">—</div>
            ) : (
              filtered.map((opt, idx) => {
                const isSelected = opt.value === value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    role="option"
                    aria-selected={isSelected}
                    className={`mg-select-option ${isSelected ? 'selected' : ''} ${idx === hiIndex ? 'highlighted' : ''}`}
                    onMouseEnter={() => setHiIndex(idx)}
                    onClick={() => choose(opt.value)}
                  >
                    <span className="mg-select-opt-left">
                      {opt.badge && <span className="mg-select-badge">{opt.badge}</span>}
                      <span className="mg-select-opt-main">
                        <span className="mg-select-opt-title">{opt.label}</span>
                        {opt.desc && <span className="mg-select-opt-desc">{opt.desc}</span>}
                      </span>
                    </span>
                    {isSelected && <Check size={14} className="mg-select-check" />}
                  </button>
                );
              })
            )}
          </div>
        </div>
      )}
    </div>
  );
}
