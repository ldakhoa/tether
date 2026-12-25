export const accessFiles = {
  chain: 'Certificate chain file',
  key: 'Private key file path',
  ca: 'Public CA file (optional)',
  dns: 'DNS settings file',
  tunnel: 'Tunnel settings file',
};

type FileKey = keyof typeof accessFiles;
export type FilePaths = Partial<Record<FileKey, string>>;

interface Task {
  label: string;
  files: FileKey[];
  check?: string;
  change?: string;
  warning?: string;
}

const certificate: FileKey[] = ['chain', 'key', 'ca'];
const dnsCheck = 'dns-check';
export const accessTasks = new Map<string, Task>([
  ['status', { label: 'Check the current certificate', files: [], check: 'status' }],
  ['import', { label: 'Import the first certificate', files: certificate, change: 'import',
    warning: 'Use the leaf certificate first, followed by the intermediate certificates. Protect the key file with mode 0600.' }],
  ['replace', { label: 'Replace the certificate', files: certificate, change: 'replace',
    warning: 'Use a new folder and the same public address. Keep the previous files until another machine confirms the new certificate.' }],
  ['rollback', { label: 'Restore the previous certificate', files: [], check: 'status', change: 'rollback',
    warning: 'Check that canRollback is true. Restoring the previous certificate pauses automatic renewals.' }],
  ['resume', { label: 'Resume renewals', files: [], check: 'status', change: 'resume',
    warning: 'The next renewal can select the newer certificate. Check that it works before resuming.' }],
  ['dns', { label: 'Check DNS settings', files: ['dns'], check: dnsCheck }],
  ['trial', { label: 'Try issuing a test certificate', files: ['dns'], check: dnsCheck, change: 'issue --staging',
    warning: 'The trial updates DNS records for validation. It leaves the active certificate alone.' }],
  ['issue', { label: 'Issue the first certificate', files: ['dns'], check: dnsCheck, change: 'issue',
    warning: 'This contacts the certificate authority and changes DNS. Review the subscriber agreement and try a test certificate first.' }],
  ['renew', { label: 'Renew a certificate', files: ['dns'], check: dnsCheck, change: 'renew',
    warning: 'Renewal can change DNS records and replace the active certificate. Use the original account and provider.' }],
  ['publish', { label: 'Publish the hub address', files: ['dns'], check: 'publish-address', change: 'publish-address',
    warning: 'Anyone who knows the name can look up the address. Check the proposed DNS record first.' }],
  ['remove', { label: 'Remove the published address', files: ['dns'], check: 'publish-address --remove', change: 'publish-address --remove',
    warning: 'Removing the DNS record can cut off access to this hub. Check the proposed removal and arrange another way in first.' }],
  ['tunnel', { label: 'Check tunnel settings', files: ['tunnel'], check: 'tunnel-check' }],
]);

export function accessPlan(action: string, paths: FilePaths) {
  const task = accessTasks.get(action);
  if (!task) return { error: 'Choose an HTTPS task.' };
  const args: string[] = [];
  for (const field of task.files) {
    const path = paths[field];
    if (!path && field === 'ca') continue;
    if (!path) return { missing: field };
    // Only absolute file names. Keep each name one shell argument, including spaces.
    if (!path.startsWith('/') || path.split('/').slice(1).some(part =>
      !/^[\p{L}\p{M}\p{N}_ .-]+$/u.test(part) || part === '.' || part === '..' || part !== part.trim())) {
      return { field, error: 'Use an absolute file path with letters, digits, spaces, dots, hyphens or underscores.' };
    }
    if (args.includes("'" + path + "'")) return { field, error: 'Choose a separate file for each path.' };
    args.push("'" + path + "'");
  }
  const command = (verb: string) => ['tether-hub access', verb, ...args].join(' ');
  const suffix = task.check?.startsWith('publish-address') ? ' --dry-run'
    : task.check === 'tunnel-check' ? '' : ' --json';
  return {
    check: task.check && command(task.check) + suffix,
    change: task.change && command(task.change),
  };
}
