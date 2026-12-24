import icon from "./icon.png";

// Shared brand logo (transparent icon.png). Size with the `size` prop; never use pixelated rendering.
export function Logo({
  size = 32,
  className,
  alt = "",
}: {
  size?: number;
  className?: string;
  alt?: string;
}) {
  return (
    <img
      src={icon}
      alt={alt}
      className={"logo-img" + (className ? " " + className : "")}
      width={size}
      height={size}
      draggable={false}
    />
  );
}
