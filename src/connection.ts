import type { Ports } from './types';

export type FrameworkId =
  | 'laravel'
  | 'nodemailer'
  | 'phpmailer'
  | 'django'
  | 'rails'
  | 'symfony'
  | 'go'
  | 'rust'
  | 'spring'
  | 'smtp_url';

export const FRAMEWORKS: { id: FrameworkId; label: string }[] = [
  { id: 'laravel', label: 'Laravel (.env)' },
  { id: 'nodemailer', label: 'Node (Nodemailer)' },
  { id: 'phpmailer', label: 'PHPMailer' },
  { id: 'django', label: 'Python (Django)' },
  { id: 'rails', label: 'Ruby on Rails' },
  { id: 'symfony', label: 'PHP (Symfony)' },
  { id: 'go', label: 'Go (net/smtp)' },
  { id: 'rust', label: 'Rust (lettre)' },
  { id: 'spring', label: 'Spring Boot' },
  { id: 'smtp_url', label: 'SMTP URL' },
];

// Quote values for Laravel's phpdotenv, including literal $ and backslashes.
export function envValue(value: string) {
  if (/^(?:true|false|empty|null|\((?:true|false|empty|null)\))$/i.test(value) || /^(['"])(.*)\1$/.test(value)) {
    value = '"' + value + '"';
  }
  if (/^[a-zA-Z0-9@._+-]+$/.test(value)) return value;
  return (
    '"' +
    value
      .replace(/\\/g, '\\\\')
      .replace(/"/g, '\\"')
      .replace(/\$/g, '\\$')
      .replace(/\n/g, '\\n')
      .replace(/\r/g, '\\r')
      .replace(/\t/g, '\\t') +
    '"'
  );
}

export function laravelConfig(address: string, password: string, ports: Ports) {
  return [
    'MAIL_MAILER=smtp',
    'MAIL_SCHEME=smtp',
    'MAIL_HOST=127.0.0.1',
    `MAIL_PORT=${ports.smtp}`,
    `MAIL_USERNAME=${envValue(address)}`,
    `MAIL_PASSWORD=${envValue(password)}`,
    `MAIL_FROM_ADDRESS=${envValue(address)}`,
    'MAIL_FROM_NAME="${APP_NAME}"',
  ].join('\n');
}

function escapeQuoted(value: string) {
  return value.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
}

export function frameworkConfig(framework: FrameworkId, address: string, password: string, ports: Ports) {
  const u = escapeQuoted(address);
  const p = escapeQuoted(password);
  const encodedUser = encodeURIComponent(address);
  const encodedPass = password.includes('•') ? password : encodeURIComponent(password);

  switch (framework) {
    case 'nodemailer':
      return [
        'const transporter = nodemailer.createTransport({',
        '  host: "127.0.0.1",',
        `  port: ${ports.smtp},`,
        '  secure: false,',
        `  auth: { user: "${u}", pass: "${p}" },`,
        '});',
      ].join('\n');
    case 'phpmailer':
      return [
        'use PHPMailer\\PHPMailer\\PHPMailer;',
        '',
        '$mail = new PHPMailer(true);',
        '$mail->isSMTP();',
        '$mail->Host = "127.0.0.1";',
        `$mail->Port = ${ports.smtp};`,
        '$mail->SMTPAuth = true;',
        '$mail->SMTPAutoTLS = false;',
        `$mail->Username = "${u}";`,
        `$mail->Password = "${p}";`,
        `$mail->setFrom("${u}", "Your app");`,
      ].join('\n');
    case 'django':
      return [
        'EMAIL_BACKEND = "django.core.mail.backends.smtp.EmailBackend"',
        'EMAIL_HOST = "127.0.0.1"',
        `EMAIL_PORT = ${ports.smtp}`,
        'EMAIL_USE_TLS = False',
        `EMAIL_HOST_USER = "${u}"`,
        `EMAIL_HOST_PASSWORD = "${p}"`,
        `DEFAULT_FROM_EMAIL = "${u}"`,
      ].join('\n');
    case 'rails':
      return [
        'config.action_mailer.delivery_method = :smtp',
        'config.action_mailer.smtp_settings = {',
        `  address: "127.0.0.1", port: ${ports.smtp},`,
        `  user_name: "${u}", password: "${p}",`,
        '  authentication: :plain, enable_starttls_auto: false',
        '}',
      ].join('\n');
    case 'symfony':
      return `MAILER_DSN=smtp://${encodedUser}:${encodedPass}@127.0.0.1:${ports.smtp}`;
    case 'go':
      return [
        `auth := smtp.PlainAuth("", "${u}", "${p}", "127.0.0.1")`,
        `err := smtp.SendMail("127.0.0.1:${ports.smtp}", auth, "${u}", []string{"to@mailgrid.test"}, msg)`,
      ].join('\n');
    case 'rust':
      return [
        'let mailer = SmtpTransport::builder_dangerous("127.0.0.1")',
        `    .port(${ports.smtp})`,
        `    .credentials(Credentials::new("${u}".into(), "${p}".into()))`,
        '    .build();',
      ].join('\n');
    case 'spring':
      return [
        'spring.mail.host=127.0.0.1',
        `spring.mail.port=${ports.smtp}`,
        `spring.mail.username=${address}`,
        `spring.mail.password=${password}`,
        'spring.mail.properties.mail.smtp.auth=true',
      ].join('\n');
    case 'smtp_url':
      return `smtp://${encodedUser}:${encodedPass}@127.0.0.1:${ports.smtp}`;
    case 'laravel':
    default:
      return laravelConfig(address, password, ports);
  }
}
