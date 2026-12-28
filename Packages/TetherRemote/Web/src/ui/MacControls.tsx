import { GlassSegmented, GlassSegmentedItem } from '@moerat/liquid-glass/react';
import { useContext, type ComponentProps } from 'react';
import { GlassAppearance, GlassControls } from './WindowGlass.tsx';
import { MacSegmentedControl as PlainSegments } from '../../../../TetherWebShared/MacControls.tsx';

export * from '../../../../TetherWebShared/MacControls.tsx';

/** Keep browser form validation, label activation and the input ref for imperative forms. */
export function MacCheckbox({ className = '', ...props }: Omit<ComponentProps<'input'>, 'type'>) {
  return <input {...props} type="checkbox" className={`mac-checkbox ${className}`.trim()} />;
}

export function MacSegmentedControl<T extends string>(props: ComponentProps<typeof PlainSegments<T>>) {
  if (!useContext(GlassAppearance)) return <PlainSegments {...props} />;
  const { options, value, disabled, ariaLabel, onChange } = props;
  return (
    <GlassControls>
      <GlassSegmented
        aria-label={ariaLabel}
        kind="radio"
        labelsInGlass={false}
        bleed={9}
        className="w-full"
        value={value}
        disabled={disabled}
        onValueChange={next => {
          const choice = options.find(item => item.value === next);
          if (choice && choice.value !== value) onChange(choice.value);
        }}
      >
        {options.map(option => (
          <GlassSegmentedItem key={option.value} value={option.value}>{option.label}</GlassSegmentedItem>
        ))}
      </GlassSegmented>
    </GlassControls>
  );
}
