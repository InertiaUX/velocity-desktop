type LoadingProps = {
  label: string
}

export function Loading({ label }: LoadingProps) {
  return (
    <p className="loading" role="status">
      <span className="loading-mark" aria-hidden="true" />
      <span>{label}</span>
    </p>
  )
}
