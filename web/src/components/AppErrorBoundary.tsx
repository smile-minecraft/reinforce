import { Component, type ErrorInfo, type ReactNode } from 'react'
import i18n from '../i18n'

interface Props {
  children: ReactNode
}

interface State {
  hasError: boolean
}

/** Last-resort screen so a failed render or unrecoverable chunk never leaves a blank page. */
export class AppErrorBoundary extends Component<Props, State> {
  state: State = { hasError: false }

  static getDerivedStateFromError(): State {
    return { hasError: true }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error('App render failed', error, info.componentStack)
  }

  render() {
    if (!this.state.hasError) return this.props.children
    return (
      <div className="flex flex-1 items-center justify-center px-6 py-12">
        <div className="max-w-[42ch] space-y-3 text-center">
          <h1 className="text-lg font-semibold text-ink">{i18n.t('appError.title')}</h1>
          <p className="text-sm text-ink-muted">{i18n.t('appError.body')}</p>
          <button
            type="button"
            onClick={() => window.location.reload()}
            className="rf-btn rf-btn-primary"
          >
            {i18n.t('appError.reload')}
          </button>
        </div>
      </div>
    )
  }
}
