/** @param {string} date  Such as 2026-12-24. */
export function formatDate(date) {
	return new Date(date).toLocaleDateString('en-GB', { dateStyle: 'long', timeZone: 'UTC' });
}
