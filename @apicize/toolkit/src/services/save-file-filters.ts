/**
 * File type filter presented in a save dialog
 */
export interface SaveFileFilter {
    name: string
    extensions: string[]
}

const KNOWN_EXTENSIONS: { [mimeType: string]: string[] } = {
    'application/json': ['json'],
    'application/xml': ['xml'],
    'text/xml': ['xml'],
    'text/html': ['html', 'htm'],
    'text/plain': ['txt'],
    'text/css': ['css'],
    'text/csv': ['csv'],
    'text/markdown': ['md'],
    'text/javascript': ['js'],
    'application/javascript': ['js'],
    'application/yaml': ['yaml', 'yml'],
    'application/x-yaml': ['yaml', 'yml'],
    'text/yaml': ['yaml', 'yml'],
    'application/gzip': ['gz'],
    'application/x-gzip': ['gz'],
    'application/x-tar': ['tar'],
    'image/jpeg': ['jpg', 'jpeg'],
    'image/svg+xml': ['svg'],
    'image/tiff': ['tif', 'tiff'],
    'image/x-icon': ['ico'],
    'image/vnd.microsoft.icon': ['ico'],
}

/**
 * Return save dialog filters for the specified Content-Type (if one can be determined),
 * followed by "All Files"
 */
export function getSaveFileFilters(contentType: string | undefined): SaveFileFilter[] {
    const filters: SaveFileFilter[] = []
    const mimeType = (contentType ?? '').split(';')[0].trim().toLowerCase()
    const i = mimeType.indexOf('/')
    if (i !== -1) {
        const subType = mimeType.substring(i + 1)
        let extensions = KNOWN_EXTENSIONS[mimeType]
        if (!extensions) {
            if (subType.endsWith('+json')) {
                extensions = ['json']
            } else if (subType.endsWith('+xml')) {
                extensions = ['xml']
            } else if (/^[a-z0-9]+$/.test(subType)) {
                // Simple subtypes (png, pdf, zip, etc.) generally match their extension
                extensions = [subType]
            }
        }
        if (extensions) {
            filters.push({ name: mimeType, extensions })
        }
    }
    filters.push({ name: 'All Files', extensions: ['*'] })
    return filters
}

/**
 * Return the file name specified in a Content-Disposition header (if any), preferring
 * the RFC 5987 encoded "filename*" parameter; any directory portion is removed
 */
export function getContentDispositionFileName(contentDisposition: string | undefined): string | undefined {
    if (!contentDisposition) {
        return undefined
    }

    let fileName: string | undefined
    const encoded = /filename\*\s*=\s*([^;]+)/i.exec(contentDisposition)
    if (encoded) {
        const value = encoded[1].trim().replace(/^"(.*)"$/, '$1')
        const parts = /^[^']*'[^']*'(.*)$/.exec(value)
        try {
            fileName = decodeURIComponent(parts ? parts[1] : value)
        } catch {
            fileName = undefined
        }
    }
    if (!fileName) {
        const plain = /filename\s*=\s*("((?:[^"\\]|\\.)*)"|[^;]+)/i.exec(contentDisposition)
        if (plain) {
            fileName = plain[2] !== undefined
                ? plain[2].replace(/\\(.)/g, '$1')
                : plain[1].trim()
        }
    }

    fileName = fileName?.split(/[\\/]/).pop()?.trim()
    return (fileName && fileName !== '.' && fileName !== '..') ? fileName : undefined
}
