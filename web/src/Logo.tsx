import icon from "./icon.png";

// Shared brand logo (transparent icon.png). Size with the `size` prop (base
// 100% px); CSS rem sizing makes it follow the 110% UI scale. Never use
// pixelated rendering.
export function Logo({
  size = 32,
  className,
  alt = "",
}: {
  size?: number;
  className?: string;
  alt?: string;
}) {
  const dim = `${size / 16}rem`;
  return (
    <img
      src={icon}
      alt={alt}
      className={"logo-img" + (className ? " " + className : "")}
      style={{ width: dim, height: dim }}
      draggable={false}
    />
  );
}
